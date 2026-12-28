use super::*;
use orion_runtime_api::Context;
use orion_state_machine::{Event, advance};

impl<B: Backend> Control<B> {
    fn record(&mut self, job: Job, event: Event, now: u64) -> Result<()> {
        let current = self.operation(job.scope, job.op)?;
        let next = advance(current, event, now)?;
        self.operations
            .get_mut(&(job.scope, job.op))
            .ok_or(Code::Internal)?
            .push(next);
        Ok(())
    }

    /// One bounded turn. The caller runs synchronous backends on a blocking worker.
    /// An uncertain effect is inspected and never executed a second time.
    pub fn reconcile(&mut self, now: u64, monotonic_ms: u64) -> Result<bool> {
        let Some(job) = self.outbox.front().copied() else {
            return Ok(false);
        };
        let op = self.operation(job.scope, job.op)?.clone();
        let mut state = self.get(job.scope, op.resource_id)?.lifecycle.clone();
        if state.metadata.generation != job.generation || state.fence != job.fence {
            self.record(job, Event::Cancel, now)?;
            self.outbox.pop_front();
            return Ok(true);
        }
        let ctx = Context {
            scope: job.scope,
            sandbox: op.resource_id,
            generation: job.generation,
            fence: job.fence,
            now: monotonic_ms,
            deadline: monotonic_ms.saturating_add(1000),
            cancelled: false,
        };
        let (before, target): (&[Phase], _) = match op.kind {
            Kind::Create => (&[Phase::Placing, Phase::Starting], Phase::Ready),
            Kind::Hibernate => (&[Phase::Hibernating], Phase::Hibernated),
            Kind::Resume => (&[Phase::Resuming], Phase::Ready),
            Kind::Delete => (&[Phase::Deleting], Phase::Deleted),
        };
        for p in before {
            state = state.observe(job.generation, job.fence, *p, now)?;
        }
        self.record(job, Event::Dispatch, now)?;
        let invoke = |backend: &mut B| match op.kind {
            Kind::Create => backend.create(ctx),
            Kind::Hibernate => backend.hibernate(ctx),
            Kind::Resume => backend.restore(ctx),
            Kind::Delete => backend.terminate(ctx),
        };
        let mut outcome = invoke(&mut self.backend);
        // The model distinguishes an expired pre-dispatch deadline from a
        // lost response. Only the former can retry with no effect.
        if matches!(outcome, Err(Code::DeadlineExceeded | Code::Unavailable)) {
            outcome = invoke(&mut self.backend);
        }
        if outcome == Err(Code::OutcomeUnknown) {
            self.record(job, Event::Uncertain, now)?;
            match self.backend.inspect(ctx) {
                Ok(phase) if phase == target => outcome = Ok(()),
                Err(Code::NotFound) if target == Phase::Deleted => outcome = Ok(()),
                _ => {}
            }
        }
        match outcome {
            Ok(()) => {
                state = state.observe(job.generation, job.fence, target, now)?;
                self.record(job, Event::Success, now)?;
            }
            Err(code) => {
                if target != Phase::Deleted {
                    state = state.fail(job.generation, job.fence, code, now)?;
                } else {
                    state.status.conditions.push(Condition {
                        reason: code,
                        observed_generation: job.generation,
                        transitioned_at: now,
                    });
                }
                if code != Code::OutcomeUnknown {
                    self.record(job, Event::Failure(code), now)?;
                }
            }
        }
        self.resources
            .get_mut(&(job.scope, op.resource_id))
            .ok_or(Code::Internal)?
            .lifecycle = state;
        self.outbox.pop_front();
        Ok(true)
    }
}

impl<B: Backend> Control<B> {
    /// Mark an observed worker loss without reviving a deleting generation.
    pub fn observe_loss(&mut self, scope: Scope, id: SandboxId, now: u64) -> Result<()> {
        let sb = self.resources.get_mut(&(scope, id)).ok_or(Code::NotFound)?;
        let state = &sb.lifecycle;
        if state.desired_state == Desired::Running && state.status.phase == Phase::Ready {
            sb.lifecycle = state.fail(
                state.metadata.generation,
                state.fence,
                Code::Unavailable,
                now,
            )?;
        }
        Ok(())
    }
}
