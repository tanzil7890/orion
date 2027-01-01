//! In-process verification using only operator-pinned keys and authenticated peer identity.
use crate::{Claims, Verifier};
use orion_errors::{Code, Result};
use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

/// Anchor wall time to a monotonic clock. Include suspend on the Linux host.
/// Fail closed on clock rollback instead of extending a grant.
pub fn now_ms() -> Result<u64> {
    static CLOCK: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let mut anchor = CLOCK.lock().map_err(|_| Code::Unavailable)?;
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Code::Unavailable)?
        .as_millis() as u64;
    advance(&mut anchor, elapsed_ms(), wall)
}

fn advance(anchor: &mut (u64, u64), tick: u64, wall: u64) -> Result<u64> {
    let (start, epoch) = *anchor;
    let lower = epoch.saturating_add(tick.checked_sub(start).ok_or(Code::Unavailable)?);
    if wall.saturating_add(100) < lower {
        return Err(Code::Unavailable);
    }
    *anchor = (tick, wall.max(lower));
    Ok(anchor.1)
}

#[cfg(target_os = "linux")]
fn elapsed_ms() -> u64 {
    orion_protocol::flash::boot_ms()
}

#[cfg(not(target_os = "linux"))]
fn elapsed_ms() -> u64 {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn authorize(
    keys: &Verifier,
    region: &str,
    subject: &str,
    token: &str,
    now: u64,
) -> Result<Claims> {
    let claims = keys.verify(token, now)?;
    if claims.subject != subject || claims.binding.region != region {
        return Err(Code::Forbidden);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_after_forward_step_cannot_extend_a_grant() {
        let mut anchor = (0, 0);
        assert_eq!(advance(&mut anchor, 10, 1000), Ok(1000));
        assert_eq!(advance(&mut anchor, 20, 10_000), Ok(10_000));
        assert_eq!(advance(&mut anchor, 22, 9999), Ok(10_002));
        assert_eq!(advance(&mut anchor, 30, 1200), Err(Code::Unavailable));
        assert_eq!(advance(&mut anchor, 31, 9999), Ok(10_011));
        assert_eq!(advance(&mut anchor, 5, 10_020), Err(Code::Unavailable));
    }
}
