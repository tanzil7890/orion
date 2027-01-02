//! The node owns replay state across edge replacements. Only metadata
//! transitions and optional durable publication hold the table lock. The
//! isolated runner owns hard deadlines. Never wait for it under this lock.
#[cfg(all(feature = "dev-replay", unix))]
mod durable;
use crate::{
    limits::*,
    replay::Replay,
    stream::{Batch, Event, Frame, Input, Output, Reason},
};
use orion_domain::RequestId;
use orion_errors::{Code, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

#[derive(Default)]
pub struct Sessions(Mutex<Table>);

#[derive(Default)]
struct Table {
    sessions: HashMap<RequestId, Session>,
    seen: HashMap<RequestId, Instant>,
    #[cfg(all(feature = "dev-replay", unix))]
    journal: Option<durable::Journal>,
}

struct Session {
    // A delayed completion must not write to a newer session even if an
    // expired ID is admitted again after both retention windows.
    instance: Arc<()>,
    owner: [u8; 32],
    token: String,
    start: Input,
    next: u32,
    last: Option<(Input, u32)>,
    phase: Phase,
    started: Instant,
    started_ms: u64,
    deadline: Instant,
    limit: usize,
    replay: Replay,
}

enum Phase {
    Waiting(String),
    Running,
    Cancelling(Option<Result<Output>>),
    Done,
    #[cfg(all(feature = "dev-replay", unix))]
    Interrupted,
}

enum Job {
    Run(String, usize, u64),
    Cancel,
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Sessions {
    /// The caller authenticates the route and live lease on **every** frame,
    /// and derives owner from the principal, policy and complete assignment.
    /// Both callbacks must target this exact worker. Cancellation requests
    /// shutdown, without claiming that no prior guest effect occurred.
    pub fn handle(
        &self,
        owner: [u8; 32],
        frame: Frame,
        budget_ms: u64,
        run: impl FnOnce(RequestId, String, usize, u64) -> Result<Output>,
        cancel: impl FnOnce(RequestId) -> Result<()>,
    ) -> Result<Batch> {
        let entered = Instant::now();
        frame.validate()?;
        let id = frame.exec_id;
        let mut table = self.0.lock().map_err(|_| Code::Unavailable)?;
        let now = Instant::now();
        let budget_ms = budget_ms.saturating_sub(now.duration_since(entered).as_millis() as u64);
        if budget_ms < MIN_TIMEOUT_MS {
            return Err(Code::DeadlineExceeded);
        }
        #[cfg(all(feature = "dev-replay", unix))]
        table.prepare(now)?;
        let session = table.open(owner, &frame, now, budget_ms)?;
        let Some(job) = session.receive(frame, now, budget_ms)? else {
            let batch = session.batch(id);
            #[cfg(all(feature = "dev-replay", unix))]
            table.persist_reply(id)?;
            return Ok(batch);
        };
        let instance = session.instance.clone();
        // A crash after publication leaves a tombstone, never a runnable job.
        #[cfg(all(feature = "dev-replay", unix))]
        let (persist_ms, callback) = {
            table.persist()?;
            if let Some(journal) = &table.journal {
                (
                    now.elapsed().as_millis() as u64,
                    Some(journal.callbacks.clone()),
                )
            } else {
                (0, None)
            }
        };
        drop(table);
        let result = match job {
            Job::Run(component, limit, ms) => {
                // Charge intent persistence time to the original call budget.
                #[cfg(all(feature = "dev-replay", unix))]
                let ms = ms.saturating_sub(persist_ms);
                let output = if ms < MIN_TIMEOUT_MS {
                    Err(Code::DeadlineExceeded)
                } else {
                    run(id, component, limit, ms)
                }
                .and_then(|out| {
                    if out.stdout.len().saturating_add(out.stderr.len()) > limit
                        || !(0..=1).contains(&out.exit_code)
                    {
                        return Err(Code::OutcomeUnknown);
                    }
                    Ok(out)
                });
                Completion::Worker(output)
            }
            Job::Cancel => Completion::Cancellation(cancel(id)),
        };
        let mut table = self.0.lock().map_err(|_| Code::Unavailable)?;
        #[cfg(all(feature = "dev-replay", unix))]
        drop(callback);
        let now = Instant::now();
        let session = table
            .sessions
            .get_mut(&id)
            .filter(|s| Arc::ptr_eq(&s.instance, &instance) && s.retained(now))
            .ok_or(Code::OutcomeUnknown)?;
        session.complete(result, now)?;
        let batch = session.batch(id);
        #[cfg(all(feature = "dev-replay", unix))]
        table.persist_reply(id)?;
        Ok(batch)
    }
}

enum Completion {
    Worker(Result<Output>),
    Cancellation(Result<()>),
}

impl Table {
    fn open(
        &mut self,
        owner: [u8; 32],
        frame: &Frame,
        now: Instant,
        budget: u64,
    ) -> Result<&mut Session> {
        self.sessions.retain(|_, s| s.retained(now));
        let id = frame.exec_id;
        if !self.sessions.contains_key(&id) {
            let Input::Start {
                timeout_ms,
                limit,
                window,
                ..
            } = frame.event
            else {
                return Err(Code::NotFound);
            };
            self.seen.retain(|_, until| now < *until);
            if self.seen.contains_key(&id) {
                return Err(Code::PreconditionFailed);
            }
            if self.sessions.len() >= MAX_SESSIONS || self.seen.len() >= MAX_HISTORY {
                return Err(Code::ResourceExhausted);
            }
            #[cfg(all(feature = "dev-replay", unix))]
            if self.journal.is_some() {
                durable::fresh(id)?;
            }
            self.seen
                .insert(id, now + Duration::from_secs(HISTORY_SECS));
            self.sessions.insert(
                id,
                Session {
                    instance: Arc::new(()),
                    owner,
                    token: frame.resume_token.clone(),
                    start: frame.event.clone(),
                    next: 1,
                    last: None,
                    phase: Phase::Waiting(String::new()),
                    started: now,
                    started_ms: timestamp(),
                    deadline: now + Duration::from_millis(timeout_ms.min(budget)),
                    limit,
                    replay: Replay::new(window),
                },
            );
        }
        let s = self.sessions.get_mut(&id).ok_or(Code::Internal)?;
        if s.owner != owner || !bool::from(s.token.as_bytes().ct_eq(frame.resume_token.as_bytes()))
        {
            return Err(Code::Forbidden);
        }
        #[cfg(all(feature = "dev-replay", unix))]
        if matches!(s.phase, Phase::Interrupted) {
            return Err(Code::OutcomeUnknown);
        }
        Ok(s)
    }
}

impl Session {
    fn retained(&self, now: Instant) -> bool {
        now < self.deadline + Duration::from_secs(REPLAY_SECS)
    }

    fn batch(&mut self, exec_id: RequestId) -> Batch {
        Batch {
            version: 1,
            exec_id,
            next_sequence: self.next,
            frames: self.replay.read(),
        }
    }

    fn receive(&mut self, frame: Frame, now: Instant, budget: u64) -> Result<Option<Job>> {
        if frame.sequence > self.next {
            return Err(Code::Conflict);
        }
        if now >= self.deadline && !matches!(self.phase, Phase::Done) {
            self.finish(Err(Code::DeadlineExceeded), now);
        }
        let ack = frame.ack_sequence;
        if frame.sequence < self.next && !matches!(frame.event, Input::Resume { .. }) {
            let duplicate = if frame.is_start() {
                if frame.event != self.start {
                    return Err(Code::IdempotencyKeyReused);
                }
                true
            } else {
                frame.sequence + 1 == self.next
                    && self
                        .last
                        .as_ref()
                        .is_some_and(|(old, old_ack)| old == &frame.event && *old_ack == ack)
            };
            if !duplicate {
                return Err(Code::Conflict);
            }
            self.replay.acknowledge(ack, None)?;
            return Ok(None);
        }

        let mut component = None;
        let mut window = None;
        match &frame.event {
            Input::Start {
                component: name, ..
            } if name != "echo" => component = Some(name.clone()),
            Input::Stdin { .. } if now >= self.deadline && matches!(self.phase, Phase::Done) => {}
            Input::Stdin { data, end } => {
                let Phase::Waiting(pending) = &self.phase else {
                    return Err(Code::Conflict);
                };
                if pending.len() + data.len() > MAX_STDIN_BYTES {
                    return Err(Code::PayloadTooLarge);
                }
                if *end {
                    if pending.is_empty() && data.is_empty() {
                        return Err(Code::InvalidArgument);
                    }
                    component = Some(format!("echo:{pending}{data}"));
                }
            }
            Input::Resume { window: n } | Input::WindowUpdate { window: n } => window = Some(*n),
            _ => {}
        }
        self.replay.acknowledge(ack, window)?;
        if frame.sequence == self.next {
            self.next += 1;
            self.last = Some((frame.event.clone(), ack));
        }
        if let Some(component) = component {
            self.deadline = self
                .deadline
                .min(now + Duration::from_millis(budget.min(MAX_TIMEOUT_MS)));
            let remaining = self.deadline.saturating_duration_since(now).as_millis() as u64;
            if remaining < MIN_TIMEOUT_MS {
                self.finish(Err(Code::DeadlineExceeded), now);
            } else {
                self.phase = Phase::Running;
                return Ok(Some(Job::Run(component, self.limit, remaining)));
            }
        } else {
            match (frame.event, &mut self.phase) {
                (Input::Stdin { data, .. }, Phase::Waiting(pending)) => pending.push_str(&data),
                (Input::Cancel {} | Input::Close {}, Phase::Waiting(_)) => {
                    self.finish(Err(Code::Cancelled), now)
                }
                (Input::Cancel {} | Input::Close {}, Phase::Running) => {
                    self.phase = Phase::Cancelling(None);
                    return Ok(Some(Job::Cancel));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn complete(&mut self, result: Completion, now: Instant) -> Result<()> {
        match (result, &mut self.phase) {
            (Completion::Worker(output), Phase::Running) => self.finish(output, now),
            (Completion::Worker(output), Phase::Cancelling(slot)) => *slot = Some(output),
            (Completion::Cancellation(Ok(())), Phase::Cancelling(_)) => {
                self.finish(Err(Code::Cancelled), now)
            }
            (Completion::Cancellation(Err(_)), Phase::Cancelling(slot)) => {
                if let Some(output) = slot.take() {
                    self.finish(output, now);
                } else {
                    self.phase = Phase::Running;
                    return Err(Code::OutcomeUnknown);
                }
            }
            (_, Phase::Done) => {}
            _ => return Err(Code::Internal),
        }
        Ok(())
    }

    fn finish(&mut self, mut result: Result<Output>, now: Instant) {
        if now >= self.deadline {
            result = Err(Code::DeadlineExceeded);
        }
        let (code, reason, stdout_bytes, stderr_bytes) = match result {
            Ok(output) => {
                self.replay.data(1, &output.stdout);
                self.replay.data(2, &output.stderr);
                (
                    Some(output.exit_code),
                    Reason::Exited,
                    output.stdout.len(),
                    output.stderr.len(),
                )
            }
            Err(code) => (None, Reason::Error(code), 0, 0),
        };
        self.replay.push(
            0,
            Event::Exit {
                code,
                signal: None,
                reason,
                started_ms: self.started_ms,
                ended_ms: timestamp(),
                duration_us: now.duration_since(self.started).as_micros() as u64,
                stdout_bytes,
                stderr_bytes,
            },
        );
        self.phase = Phase::Done;
    }
}

#[cfg(test)]
#[path = "../../../tests/chaos/stream-reconnect/reconnect.rs"]
mod tests;
