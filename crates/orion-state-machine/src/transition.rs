use orion_domain::Phase::{self, *};

/// Observations never change intent. Deletion may preempt any live phase.
pub fn legal(from: Phase, to: Phase) -> bool {
    matches!(
        (from, to),
        (Pending, Placing)
            | (Placing, Starting)
            | (Starting, Ready)
            | (Ready, Busy)
            | (Busy, Ready)
            | (Ready, Hibernating)
            | (Hibernating, Hibernated)
            | (Hibernated, Resuming)
            | (Resuming, Ready)
            | (Ready | Busy | Hibernated, Stopping)
            | (Stopping, Stopped)
            | (Stopped | Failed, Starting)
            | (
                Pending | Placing | Starting | Ready | Busy | Hibernating | Resuming | Stopping,
                Failed
            )
            | (Deleting, Deleted)
    ) || (to == Deleting && !matches!(from, Deleting | Deleted))
}
