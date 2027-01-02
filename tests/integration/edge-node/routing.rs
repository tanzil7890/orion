//! Route real signed messages through an in-process gateway and node. Only
//! the transport and worker are test doubles. Linux exercises sockets and KVM.
mod fixture;

use fixture::*;
use orion_crypto::route_token::{MAX_TTL_MS, Signer};
use orion_domain::{NodeId, ProjectId, RequestId};
use orion_edge::{
    Batch, Binding, Frame, Input, Output, Request, Update,
    directory::Directory,
    metrics::Metrics,
    node::{Node, Worker},
    proxy::{Backend, Gateway},
};
use orion_errors::{Code, Result};
use orion_exec::stream::Event;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Pause {
    at: u64,
    checks: AtomicU64,
    reached: mpsc::Sender<()>,
    proceed: Mutex<mpsc::Receiver<()>>,
}

struct Counter {
    route: Binding,
    calls: AtomicU64,
    budget: AtomicU64,
    pause: Option<Pause>,
}

impl Counter {
    fn new() -> Self {
        Self {
            route: binding(),
            calls: AtomicU64::new(0),
            budget: AtomicU64::new(5000),
            pause: None,
        }
    }

    fn pause_at(at: u64) -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reached, wait) = mpsc::channel();
        let (release, proceed) = mpsc::channel();
        let worker = Self {
            pause: Some(Pause {
                at,
                checks: AtomicU64::new(0),
                reached,
                proceed: Mutex::new(proceed),
            }),
            ..Self::new()
        };
        (worker, wait, release)
    }

    fn node(&self, issuer: &Signer) -> Result<Node<&Self>> {
        let node = Node::new(
            self.route.lease.node,
            keys(issuer),
            self.route.region.clone(),
            self,
        )?;
        node.apply(update(issuer, &self.route, false))?;
        Ok(node)
    }
}

impl Worker for &Counter {
    fn remaining_ms(&self, b: &Binding) -> Result<u64> {
        if b != &self.route {
            return Err(Code::Forbidden);
        }
        if let Some(pause) = &self.pause
            && pause.checks.fetch_add(1, Relaxed) + 1 == pause.at
        {
            pause.reached.send(()).unwrap();
            pause
                .proceed
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
        }
        Ok(self.budget.load(Relaxed))
    }

    fn run(
        &self,
        b: &Binding,
        _: RequestId,
        component: String,
        limit: usize,
        timeout: u64,
    ) -> Result<Output> {
        assert_eq!(component, "increment");
        assert_eq!(limit, 64);
        assert!((10..=self.remaining_ms(b)?).contains(&timeout));
        Ok(Output {
            stdout: (self.calls.fetch_add(1, Relaxed) + 1).to_string(),
            stderr: String::new(),
            exit_code: 0,
        })
    }

    fn cancel(&self, _: &Binding, _: RequestId) -> Result<()> {
        panic!("no live cancellation in this fixture")
    }
}

enum Fault {
    None,
    UnsignedLookup,
    LoseReply,
    WrongId,
}

struct Link<'a> {
    node: &'a Node<&'a Counter>,
    fault: Fault,
}

impl Backend for Link<'_> {
    fn lookup(&self, binding: &Binding, _: &Metrics) -> Result<String> {
        if matches!(self.fault, Fault::UnsignedLookup) {
            return Ok("unsigned".into());
        }
        self.node.lookup(binding)
    }

    fn forward(&self, _: &Binding, request: Request, _: &Metrics) -> Result<Batch> {
        let mut batch = self.node.handle(SUBJECT, request)?;
        match self.fault {
            Fault::LoseReply => return Err(Code::OutcomeUnknown),
            Fault::WrongId => batch.exec_id = RequestId::generate(),
            _ => {}
        }
        Ok(batch)
    }
}

fn edge<'a>(
    issuer: &Signer,
    node: &'a Node<&'a Counter>,
    fault: Fault,
) -> Result<Gateway<Link<'a>>> {
    Gateway::new(keys(issuer), "local".into(), Link { node, fault })
}

fn resume(token: &str, frame: &Frame, ack: u32) -> Request {
    Request {
        token: token.into(),
        frame: Frame {
            sequence: 2,
            ack_sequence: ack,
            event: Input::Resume { window: 64 },
            ..frame.clone()
        },
    }
}

#[test]
fn drain_and_edge_replacement_recover_ordered_output_without_redispatch() -> Result<()> {
    let issuer = signer();
    let worker = Counter::new();
    let node = worker.node(&issuer)?;
    let first = edge(&issuer, &node, Fault::None)?;
    first.apply(update(&issuer, &worker.route, false))?;
    let grant = token(&issuer, &worker.route);
    let request = start(&grant, 0);
    let frame = request.frame.clone();
    let status = first.handle(SUBJECT, request)?;
    assert_eq!(status.frames.len(), 1);
    assert!(matches!(status.frames[0].event, Event::Status { .. }));
    assert_eq!(first.metrics.snapshot().misses, 0);
    assert_eq!(first.drain(MAX_TTL_MS + 1), Err(Code::InvalidArgument));
    first.drain(MAX_TTL_MS)?;
    assert_eq!(
        first.handle(SUBJECT, start(&grant, 64)),
        Err(Code::Unavailable)
    );
    let expected = first.handle(SUBJECT, resume(&grant, &frame, 1))?;
    assert_eq!(expected.frames.len(), 2);
    assert_eq!(
        (expected.frames[0].sequence, expected.frames[1].sequence),
        (2, 3)
    );
    assert!(matches!(&expected.frames[0].event, Event::Stdout { data } if data == "1"));
    assert!(matches!(
        expected.frames[1].event,
        Event::Exit { code: Some(0), .. }
    ));
    first.drain(0)?;
    first.drain(MAX_TTL_MS)?;
    assert_eq!(
        first.handle(SUBJECT, resume(&grant, &frame, 1)),
        Err(Code::Unavailable)
    );
    drop(first);

    let next = edge(&issuer, &node, Fault::None)?;
    let refreshed = token(&issuer, &worker.route);
    assert_eq!(
        next.handle(SUBJECT, resume(&refreshed, &frame, 1))?,
        expected
    );
    assert_eq!(next.metrics.snapshot().misses, 1);
    assert_eq!(worker.calls.load(Relaxed), 1);
    next.handle(SUBJECT, start(&refreshed, 64))?;
    assert_eq!(next.metrics.snapshot().misses, 1);
    assert_eq!(worker.calls.load(Relaxed), 2);
    let stats = node.metrics.snapshot();
    assert_eq!(stats.dispatch.iter().sum::<u64>(), 2);
    assert_eq!(stats.auth.iter().sum::<u64>(), 4);
    Ok(())
}

#[test]
fn both_hops_check_credentials_and_the_worker_checks_the_full_scope() -> Result<()> {
    let issuer = signer();
    let worker = Counter::new();
    let node = worker.node(&issuer)?;
    let edge = edge(&issuer, &node, Fault::None)?;
    let route = &worker.route;
    let mut remote = route.clone();
    remote.region = "other".into();
    let mut other_node = route.clone();
    other_node.lease.node = NodeId::generate();
    assert_eq!(
        node.apply(update(&issuer, &other_node, false)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        edge.apply(update(&issuer, &remote, false)),
        Err(Code::Forbidden)
    );
    for (subject, grant, code) in [
        ("other", token(&issuer, route), Code::Forbidden),
        (SUBJECT, token(&issuer, &remote), Code::Forbidden),
        (SUBJECT, token(&signer(), route), Code::Unauthenticated),
        (
            SUBJECT,
            issuer.issue(route, SUBJECT, 1, 2)?,
            Code::DeadlineExceeded,
        ),
        (
            SUBJECT,
            update(&issuer, route, false),
            Code::Unauthenticated,
        ),
    ] {
        assert_eq!(edge.handle(subject, start(&grant, 64)), Err(code));
        assert_eq!(node.handle(subject, start(&grant, 64)), Err(code));
    }
    assert_eq!(edge.metrics.snapshot().misses, 0);
    let mut sibling = route.clone();
    sibling.scope.project = ProjectId::generate();
    let grant = token(&issuer, &sibling);
    let signed = update(&issuer, &sibling, false);
    edge.apply(signed.clone())?;
    node.apply(signed)?;
    assert_eq!(
        edge.handle(SUBJECT, start(&grant, 64)),
        Err(Code::Forbidden)
    );
    assert_eq!(worker.calls.load(Relaxed), 0);
    Ok(())
}

#[test]
fn an_expired_writer_or_revoked_route_blocks_even_replay_on_a_warm_edge() -> Result<()> {
    let issuer = signer();
    let worker = Counter::new();
    let node = worker.node(&issuer)?;
    let edge = edge(&issuer, &node, Fault::None)?;
    let route = &worker.route;
    let grant = token(&issuer, route);
    let request = start(&grant, 0);
    let frame = request.frame.clone();
    edge.handle(SUBJECT, request)?;
    let replay = || edge.handle(SUBJECT, resume(&grant, &frame, 1));
    worker.budget.store(0, Relaxed);
    assert_eq!(replay(), Err(Code::DeadlineExceeded));
    worker.budget.store(5000, Relaxed);
    let revoked = update(&issuer, route, true);
    node.apply(revoked.clone())?;
    assert_eq!(replay(), Err(Code::Forbidden));
    assert_eq!(
        node.apply(update(&issuer, route, false)),
        Err(Code::StaleFence)
    );
    edge.apply(revoked)?;
    let hits = node.metrics.snapshot().total;
    assert_eq!(
        edge.apply(update(&issuer, route, false)),
        Err(Code::StaleFence)
    );
    assert_eq!(replay(), Err(Code::Forbidden));
    assert_eq!(node.metrics.snapshot().total, hits);
    assert_eq!(edge.metrics.snapshot().misses, 1);
    assert_eq!(worker.calls.load(Relaxed), 1);
    Ok(())
}

#[test]
fn reject_unsigned_miss_and_never_retry_uncertain_effects() -> Result<()> {
    let issuer = signer();
    let worker = Counter::new();
    let node = worker.node(&issuer)?;
    let grant = token(&issuer, &worker.route);
    let forged = edge(&issuer, &node, Fault::UnsignedLookup)?;
    assert_eq!(
        forged.handle(SUBJECT, start(&grant, 64)),
        Err(Code::Unauthenticated)
    );
    assert_eq!(worker.calls.load(Relaxed), 0);
    let healthy = edge(&issuer, &node, Fault::None)?;
    for fault in [Fault::LoseReply, Fault::WrongId] {
        let broken = edge(&issuer, &node, fault)?;
        let request = start(&grant, 64);
        let frame = request.frame.clone();
        assert_eq!(broken.handle(SUBJECT, request), Err(Code::OutcomeUnknown));
        let recovered = healthy.handle(SUBJECT, resume(&grant, &frame, 0))?;
        assert_eq!(recovered.frames.len(), 3);
    }
    assert_eq!(worker.calls.load(Relaxed), 2);
    assert_eq!(node.metrics.snapshot().total.iter().sum::<u64>(), 4);
    Ok(())
}

#[test]
fn revocation_during_the_pre_dispatch_worker_check_prevents_execution() -> Result<()> {
    let issuer = signer();
    let (worker, wait, release) = Counter::pause_at(2);
    let node = worker.node(&issuer)?;
    let gateway = edge(&issuer, &node, Fault::None)?;
    // Avoid the worker lookup on a cold cache. The second check is the
    // one just before dispatch. Hold it until the node accepts withdrawal.
    gateway.apply(update(&issuer, &worker.route, false))?;
    let request = start(&token(&issuer, &worker.route), 64);
    std::thread::scope(|scope| {
        let task = scope.spawn(|| gateway.handle(SUBJECT, request));
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        node.apply(update(&issuer, &worker.route, true)).unwrap();
        release.send(()).unwrap();
        assert_eq!(task.join().unwrap(), Err(Code::Forbidden));
    });
    assert_eq!(worker.calls.load(Relaxed), 0);
    Ok(())
}

#[test]
fn only_one_lookup_is_in_flight_and_drain_wins_during_a_miss() -> Result<()> {
    let issuer = signer();
    let (worker, wait, release) = Counter::pause_at(1);
    let node = worker.node(&issuer)?;
    let gateway = edge(&issuer, &node, Fault::None)?;
    let grant = token(&issuer, &worker.route);
    std::thread::scope(|scope| {
        let call = || gateway.handle(SUBJECT, start(&grant, 64));
        let task = scope.spawn(call);
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(call(), Err(Code::ResourceExhausted));
        gateway.drain(5000).unwrap();
        release.send(()).unwrap();
        assert_eq!(task.join().unwrap(), Err(Code::Unavailable));
    });
    assert_eq!(gateway.metrics.snapshot().misses, 1);
    assert_eq!(worker.calls.load(Relaxed), 0);
    Ok(())
}

#[test]
fn a_slow_cold_lookup_cannot_dispatch_after_the_ingress_deadline() -> Result<()> {
    let issuer = signer();
    let (worker, wait, release) = Counter::pause_at(1);
    let node = worker.node(&issuer)?;
    let gateway = edge(&issuer, &node, Fault::None)?;
    let grant = token(&issuer, &worker.route);
    std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            let until = Instant::now() + Duration::from_millis(250);
            gateway.handle_until(SUBJECT, start(&grant, 64), until)
        });
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        std::thread::sleep(Duration::from_millis(251));
        release.send(()).unwrap();
        assert_eq!(task.join().unwrap(), Err(Code::DeadlineExceeded));
    });
    assert_eq!(gateway.metrics.snapshot().misses, 1);
    assert_eq!(worker.calls.load(Relaxed), 0);
    gateway.handle(SUBJECT, start(&grant, 64))?;
    assert_eq!(worker.calls.load(Relaxed), 1);
    Ok(())
}

#[test]
fn directory_fences_generations_revisions_and_policy_changes_independently() -> Result<()> {
    let issuer = signer();
    let mut directory = Directory::new(keys(&issuer), "local".into(), 1)?;
    let record = |route: &Binding, issued_ms| {
        issuer.publish(&Update {
            binding: route.clone(),
            revoked: false,
            issued_ms,
            expires_ms: issued_ms + 100,
        })
    };
    let first = binding();
    let mut policy = first.clone();
    policy.policy = [2; 32];
    directory.apply(record(&first, 10)?, 10)?;
    assert_eq!(
        directory.apply(record(&policy, 11)?, 11),
        Err(Code::StaleFence)
    );
    policy.revision += 1;
    directory.apply(record(&policy, 12)?, 12)?;
    assert_eq!(directory.resolve(&first, 13), Err(Code::StaleFence));
    assert_eq!(
        directory.apply(record(&policy, 11)?, 13),
        Err(Code::StaleFence)
    );

    let mut next = policy.clone();
    next.revision += 1;
    next.lease.id = Uuid::new_v4();
    next.lease.generation = next.lease.generation.next()?;
    next.lease.fence = next.lease.fence.next()?;
    directory.apply(record(&next, 14)?, 14)?;
    assert_eq!(directory.resolve(&policy, 15), Err(Code::StaleFence));
    let mut stale_generation = next.clone();
    stale_generation.revision += 1;
    let mut stale_fence = stale_generation.clone();
    let mut different_lease = stale_generation.clone();
    let mut old_revision = next.clone();
    stale_generation.lease.generation = policy.lease.generation;
    stale_fence.lease.fence = policy.lease.fence;
    different_lease.lease.id = Uuid::new_v4();
    old_revision.revision = policy.revision;
    for invalid in [stale_generation, stale_fence, different_lease, old_revision] {
        assert_eq!(
            directory.apply(record(&invalid, 15)?, 15),
            Err(Code::StaleFence)
        );
    }
    assert_eq!(directory.resolve(&next, 113)?, 114);
    assert_eq!(directory.resolve(&next, 114), Err(Code::NotFound));
    // A short positive record still protects against older unexpired grants.
    let other = binding();
    assert_eq!(
        directory.apply(record(&other, 114)?, 114),
        Err(Code::ResourceExhausted)
    );
    let after = 14 + MAX_TTL_MS;
    directory.apply(record(&other, after)?, after)?;
    assert_eq!(directory.resolve(&other, after)?, after + 100);
    Ok(())
}
