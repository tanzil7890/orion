use orion_domain::*;
use orion_errors::{Code, Result};

/// Time is monotonic milliseconds from the adapter's injected clock.
#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub scope: Scope,
    pub sandbox: SandboxId,
    pub generation: Generation,
    pub fence: Fence,
    pub now: u64,
    pub deadline: u64,
    pub cancelled: bool,
}
impl Context {
    pub fn check(&self, delay_ms: u64) -> Result<()> {
        if self.cancelled {
            return Err(Code::Cancelled);
        }
        if self.deadline.saturating_sub(self.now) > 30_000 {
            return Err(Code::InvalidArgument);
        }
        if self.now.saturating_add(delay_ms) >= self.deadline {
            return Err(Code::DeadlineExceeded);
        }
        Ok(())
    }
}
