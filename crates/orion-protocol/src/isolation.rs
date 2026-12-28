//! A single closed, local-only profile. Extend with a new profile, never
//! interpret a supplied filename, broker address or policy expression.
use crate::{Artifact, Policy};
use orion_domain::Limits;
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Fixture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub runtime: Runtime,
    pub limits: Limits,
    pub artifact: Artifact,
    pub manifest_digest: [u8; 32],
    pub policy: Policy,
    pub policy_digest: [u8; 32],
    pub broker_endpoints: [(); 0],
}

impl Profile {
    pub fn fixture() -> Result<Self> {
        Ok(Self {
            runtime: Runtime::Fixture,
            limits: Limits::new(100, 64)?,
            artifact: Artifact::DevV1,
            manifest_digest: Sha256::digest(b"orion.fixture.v1/read+increment").into(),
            policy: Policy::DenyAll,
            policy_digest: Sha256::digest(b"orion.policy.v1/deny-all").into(),
            broker_endpoints: [],
        })
    }
    pub fn verify(&self) -> Result<()> {
        if self != &Self::fixture()? {
            return Err(Code::PreconditionFailed);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn monotonic_ms() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// Node and runner are in the same monotonic clock domain. Never add the
/// requested duration to the arrival time. Reserve 25 ms for local shutdown.
pub fn remaining(expires_ms: u64, now_ms: u64) -> Result<Duration> {
    let budget = expires_ms.saturating_sub(now_ms);
    if !(26..=30_000).contains(&budget) {
        return Err(Code::DeadlineExceeded);
    }
    Ok(Duration::from_millis(budget - 25))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_lease_extension_on_delay_or_overflow() {
        for deadline in [0, 1, 100, 125, 30101, u64::MAX] {
            assert_eq!(remaining(deadline, 100), Err(Code::DeadlineExceeded));
        }
        assert_eq!(remaining(300, 150), Ok(Duration::from_millis(125)));
    }
    #[test]
    fn exact_fixture_identity_and_no_brokers() {
        let mut p = Profile::fixture().unwrap();
        p.policy_digest[2] ^= 1;
        assert!(p.verify().is_err());
        let mut p = Profile::fixture().unwrap();
        p.manifest_digest[7] ^= 1;
        assert!(p.verify().is_err());
        let mut p = Profile::fixture().unwrap();
        p.limits = Limits::new(101, 64).unwrap();
        assert!(p.verify().is_err());
        let mut v = serde_json::to_value(p).unwrap();
        v["broker_endpoints"] = serde_json::json!(["unix:///anything"]);
        assert!(serde_json::from_value::<Profile>(v).is_err());
    }
}
