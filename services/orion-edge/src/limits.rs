//! Fixed, fail-closed token buckets. Bound untrusted cardinality separately
//! from connection work. Charge all four dimensions atomically per frame.
use crate::Claims;
use orion_domain::{SandboxId, Scope};
use orion_errors::{Code, Result};
use std::collections::HashMap;

#[derive(Eq, Hash, PartialEq)]
enum Key {
    Principal(String),
    Project(Scope),
    Sandbox(Scope, SandboxId),
    Class(bool),
}

impl Key {
    fn burst(&self) -> u64 {
        match self {
            Self::Principal(_) => 128,
            Self::Project(_) => 256,
            Self::Sandbox(_, _) => 64,
            Self::Class(true) => 512,
            Self::Class(false) => 1024,
        }
    }
}

#[derive(Default)]
pub(crate) struct Limits(HashMap<Key, (u64, u64)>);

impl Limits {
    pub fn admit(&mut self, c: &Claims, start: bool, now: u64) -> Result<()> {
        let b = &c.binding;
        let keys = [
            Key::Principal(c.subject.clone()),
            Key::Project(b.scope),
            Key::Sandbox(b.scope, b.lease.sandbox),
            Key::Class(start),
        ];
        const CAP: usize = 4096;
        if self.0.len() + keys.len() > CAP {
            self.0
                .retain(|_, (_, last)| last.saturating_add(1000) > now);
            if self.0.len() + keys.iter().filter(|k| !self.0.contains_key(k)).count() > CAP {
                return Err(Code::ResourceExhausted);
            }
        }
        let credit = keys.each_ref().map(|k| {
            let burst = k.burst();
            let max = burst * 1000;
            self.0.get(k).map_or((max, now), |&(n, last)| {
                // A delayed frame can spend credit, but cannot move the
                // refill clock back and account for the same interval twice.
                let at = now.max(last);
                (max.min(n + (at - last).min(1000) * burst), at)
            })
        });
        if credit.iter().any(|&(n, _)| n < 1000) {
            return Err(Code::ResourceExhausted);
        }
        for (key, (n, at)) in keys.into_iter().zip(credit) {
            self.0.insert(key, (n - 1000, at));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Verifier};
    use orion_crypto::route_token::Signer;
    use orion_domain::{Fence, Generation, NodeId, OperationId, OrganizationId, ProjectId};
    use orion_placement::{Lease, Resources};
    use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
    use uuid::Uuid;

    const NOW: u64 = 1_000;
    const FULL: Result<()> = Err(Code::ResourceExhausted);

    fn claims() -> Claims {
        let binding = Binding {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            lease: Lease {
                id: Uuid::new_v4(),
                operation: OperationId::generate(),
                sandbox: SandboxId::generate(),
                node: NodeId::generate(),
                generation: Generation::FIRST,
                fence: Fence::FIRST.next().unwrap(),
                resources: Resources {
                    cpu_millis: 1000,
                    memory_mib: 384,
                    disk_mib: 128,
                    slots: 1,
                },
            },
            region: "local".into(),
            policy: [1; 32],
            revision: 1,
        };
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let issuer = Signer::from_pkcs8(1, key.as_ref()).unwrap();
        let verifier = Verifier::new(1, issuer.public()).unwrap();
        let token = issuer.issue(&binding, "alice", 1, 10_001).unwrap();
        verifier.verify(&token, NOW).unwrap()
    }

    fn burst(limits: &mut Limits, c: &Claims, start: bool, n: usize) {
        for _ in 0..n {
            limits.admit(c, start, NOW).unwrap();
        }
    }

    #[test]
    fn sandbox_spans_principals_revisions_and_frame_types() {
        let mut c = claims();
        let mut limits = Limits::default();
        burst(&mut limits, &c, true, 64);
        c.subject = "bob".into();
        c.binding.revision += 1;
        let project = Key::Project(c.binding.scope);
        let before = limits.0[&project];
        assert_eq!(limits.admit(&c, false, NOW), FULL);
        // Rejection cannot charge the project or allocate new buckets.
        assert_eq!(limits.0[&project], before);
        assert_eq!(limits.0.len(), 4);
        c.binding.scope.org = OrganizationId::generate();
        limits.admit(&c, false, NOW).unwrap();
    }

    #[test]
    fn principal_follows_subject_across_projects() {
        let mut c = claims();
        let mut limits = Limits::default();
        for _ in 0..2 {
            burst(&mut limits, &c, true, 64);
            c.binding.scope.project = ProjectId::generate();
            c.binding.lease.sandbox = SandboxId::generate();
        }
        assert_eq!(limits.admit(&c, false, NOW), FULL);
        c.subject = "bob".into();
        limits.admit(&c, false, NOW).unwrap();
    }

    #[test]
    fn project_aggregates_sandboxes_and_principals_within_one_organization() {
        let mut c = claims();
        let mut limits = Limits::default();
        for i in 0..4 {
            burst(&mut limits, &c, true, 64);
            c.binding.lease.sandbox = SandboxId::generate();
            c.subject = format!("next-{i}");
        }
        assert_eq!(limits.admit(&c, false, NOW), FULL);
        c.binding.scope.org = OrganizationId::generate();
        limits.admit(&c, false, NOW).unwrap();
    }

    #[test]
    fn global_start_pressure_preserves_control_frame_capacity() {
        let mut c = claims();
        let mut limits = Limits::default();
        for (start, groups) in [(true, 8), (false, 16)] {
            for i in 0..groups {
                burst(&mut limits, &c, start, 64);
                c.subject = format!("next-{start}-{i}");
                c.binding.scope.project = ProjectId::generate();
                c.binding.lease.sandbox = SandboxId::generate();
            }
            assert_eq!(limits.admit(&c, start, NOW), FULL);
        }
        assert_eq!(limits.admit(&c, true, NOW), FULL);
    }

    #[test]
    fn refill_keeps_fractional_credit_and_caps_after_idle() {
        let c = claims();
        let mut limits = Limits::default();
        burst(&mut limits, &c, true, 64);
        assert_eq!(limits.admit(&c, true, NOW + 15), FULL);
        limits.admit(&c, true, NOW + 16).unwrap();
        assert_eq!(limits.admit(&c, true, NOW + 31), FULL);
        limits.admit(&c, true, NOW + 32).unwrap();
        // 125 ms at 64 frames/second admits eight in total, including
        // the two above. Rounding down after each debit loses a frame.
        for i in 3..=8_u64 {
            limits
                .admit(&c, true, NOW + (i * 1000).div_ceil(64))
                .unwrap();
        }
        assert_eq!(limits.admit(&c, true, NOW + 125), FULL);
        for _ in 0..64 {
            limits.admit(&c, true, NOW + 5000).unwrap();
        }
        assert_eq!(limits.admit(&c, true, NOW + 5000), FULL);
    }

    #[test]
    fn reordered_requests_cannot_refill_twice_for_the_same_interval() {
        let c = claims();
        let mut limits = Limits::default();
        burst(&mut limits, &c, true, 63);
        limits.admit(&c, true, NOW - 16).unwrap();
        assert_eq!(limits.admit(&c, true, NOW), FULL);
        limits.admit(&c, true, NOW + 16).unwrap();
    }

    #[test]
    fn cardinality_pressure_preserves_active_counters_and_reclaims_idle_ones() {
        let mut c = claims();
        let mut limits = Limits::default();
        // 1,364 distinct triples plus the two class buckets leave two slots.
        for i in 0..1364 {
            c.subject = format!("client-{i}");
            c.binding.scope.project = ProjectId::generate();
            c.binding.lease.sandbox = SandboxId::generate();
            limits.admit(&c, i < 512, NOW).unwrap();
        }
        c.binding.scope.project = ProjectId::generate();
        c.binding.lease.sandbox = SandboxId::generate();
        limits.admit(&c, false, NOW).unwrap();
        assert_eq!(limits.0.len(), 4096);
        let mut new = c.clone();
        new.subject = "new".into();
        assert_eq!(limits.admit(&new, false, NOW + 999), FULL);
        limits.admit(&c, false, NOW + 999).unwrap();
        assert_eq!(limits.0.len(), 4096);
        limits.admit(&new, false, NOW + 1000).unwrap();
        assert_eq!(limits.0.len(), 5);
        assert_eq!(
            limits.0[&Key::Sandbox(c.binding.scope, c.binding.lease.sandbox)].0,
            62_064
        );
    }
}
