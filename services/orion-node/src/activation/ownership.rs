//! Durable ownership, single-use resume authority and admission accounting.
use super::*;

impl<R: Runner> Agent<R> {
    /// Preserve the high-water fence across node restart and failed effects.
    pub(super) fn authority(&mut self, cmd: &Command) -> Result<History> {
        self.journal.check()?;
        let Some(entry) = self
            .journal
            .entries
            .get_mut(&(cmd.scope, cmd.lease.sandbox))
        else {
            return if matches!(cmd.action, Action::Resume { .. }) {
                Err(Code::StaleFence)
            } else {
                Ok(History::New)
            };
        };
        let old = entry.command.lease;
        if old == cmd.lease {
            return Ok(match (entry.outcome, entry.command.action) {
                (Outcome::Stopped, _) => History::Stopped,
                (Outcome::Hibernated { checkpoint }, _) => History::Hibernated(checkpoint),
                (_, Action::Inspect) => History::InspectionOnly,
                (_, Action::Stop) => History::Stopping,
                (_, Action::Hibernate) => History::Hibernating,
                _ if entry.stored() => History::Stored,
                _ => History::Started,
            });
        }
        if old.fence >= cmd.lease.fence
            || old.generation > cmd.lease.generation
            || old.id == cmd.lease.id
        {
            return Err(Code::StaleFence);
        }
        // Never replace a retained checkpoint with an inspection tombstone,
        // a fresh start, or a request for a different storage reservation.
        if let Action::Resume { checkpoint } = cmd.action {
            return if entry.outcome == (Outcome::Hibernated { checkpoint })
                && entry.stored()
                && cmd.lease.operation != old.operation
                && cmd.lease.generation == old.generation.next()?.next()?
                && cmd.lease.fence == old.fence.next()?
                && cmd.lease.resources == old.resources
            {
                Ok(History::New)
            } else {
                Err(Code::StaleFence)
            };
        }
        if entry.stored() || cmd.action == Action::StartStored {
            return Err(Code::StaleFence);
        }
        if entry.outcome != Outcome::Stopped {
            if self.runner.inspect(&entry.command) != Ok(Status::Stopped) {
                return Err(Code::Conflict);
            }
            entry.outcome = Outcome::Stopped;
        }
        Ok(History::New)
    }

    /// A confirmed sleep frees compute only. Count its disk reservation
    /// exactly once, including when admitting the matching resume.
    pub(super) fn admit(&mut self, cmd: &Command, deadline: Deadline) -> Result<()> {
        let mut demand = cmd.lease.resources;
        for (&key, entry) in &self.journal.entries {
            if matches!(entry.outcome, Outcome::Hibernated { .. })
                && key != (cmd.scope, cmd.lease.sandbox)
            {
                demand.disk_mib = demand
                    .disk_mib
                    .checked_add(entry.command.lease.resources.disk_mib)
                    .ok_or(Code::ResourceExhausted)?;
            }
        }
        if !self.node.capacity.fits(demand) {
            return Err(Code::ResourceExhausted);
        }
        // When there is already room, no external probe is necessary.
        let mut charged = self
            .journal
            .entries
            .values_mut()
            .filter(|entry| matches!(entry.outcome, Outcome::Ready | Outcome::Unknown));
        let mut used = demand;
        for entry in &mut charged {
            if deadline.remaining() <= READY_MARGIN {
                return Err(Code::DeadlineExceeded);
            }
            used = used
                .checked_add(entry.command.lease.resources)
                .ok_or(Code::ResourceExhausted)?;
        }
        if self.node.capacity.fits(used) {
            return Ok(());
        }
        // A stored assignment requires durable cleanup evidence. Only the
        // signed withdrawal/inspection path can release its reservation.
        for entry in self.journal.entries.values_mut().filter(|entry| {
            !entry.stored() && matches!(entry.outcome, Outcome::Ready | Outcome::Unknown)
        }) {
            if deadline.remaining() <= READY_MARGIN {
                return Err(Code::DeadlineExceeded);
            }
            if self.runner.inspect(&entry.command) == Ok(Status::Stopped) {
                entry.outcome = Outcome::Stopped;
                used = used
                    .checked_sub(entry.command.lease.resources)
                    .ok_or(Code::Internal)?;
                if self.node.capacity.fits(used) {
                    return Ok(());
                }
            }
        }
        Err(Code::ResourceExhausted)
    }
}
