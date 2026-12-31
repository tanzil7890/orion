use crate::Resources;
use serde::{Deserialize, Serialize};

/// Optional, bounded preferences. They can never supply missing capacity or
/// grant a capability. Absent telemetry contributes no bonus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hints {
    pub warm_template: bool,
    pub cached_image: bool,
    pub idle_runner: bool,
    pub activation_ms: Option<u32>,
    pub cache_pressure_pct: u8,
    pub error_rate_pct: u8,
    pub throttled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Factors {
    pub locality: i64,
    pub readiness: i64,
    pub headroom: i64,
    pub penalty: i64,
    pub spread: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub resources: Resources,
    pub factors: Factors,
    /// Higher is better. Break equal scores by stable node ID.
    pub score: i64,
}

impl Decision {
    /// Prefer a fresh failure domain and then a fresh node for this project.
    /// These bounded bonuses cannot override hard admission.
    pub fn with_project_load(mut self, same_node: bool, same_domain: bool) -> Self {
        let bonus = 25 * i64::from(!same_node) + 50 * i64::from(!same_domain);
        self.score += bonus - self.factors.spread;
        self.factors.spread = bonus;
        self
    }
}

pub(crate) fn rank(
    h: Hints,
    capacity: Resources,
    free: Resources,
    resources: Resources,
) -> Decision {
    // CPU and memory each contribute up to 100 points after admission.
    let percent = |n: u32, total: u32| 100 * i64::from(n) / i64::from(total);
    let factors = Factors {
        spread: 0,
        locality: 100 * i64::from(h.warm_template) + 50 * i64::from(h.cached_image),
        readiness: 50 * i64::from(h.idle_runner)
            + h.activation_ms
                .map_or(0, |ms| i64::from(100u32.saturating_sub(ms))),
        headroom: percent(free.cpu_millis, capacity.cpu_millis)
            + percent(free.memory_mib, capacity.memory_mib),
        penalty: i64::from(h.cache_pressure_pct)
            + 2 * i64::from(h.error_rate_pct)
            + 100 * i64::from(h.throttled),
    };
    Decision {
        resources,
        score: factors.locality + factors.readiness + factors.headroom - factors.penalty,
        factors,
    }
}
