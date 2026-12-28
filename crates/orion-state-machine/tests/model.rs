use orion_domain::{Phase::*, *};
use orion_state_machine::*;

#[test]
fn arbitrary_delays_and_duplicates_preserve_invariants() {
    let phases = [
        Pending,
        Placing,
        Starting,
        Ready,
        Busy,
        Hibernating,
        Hibernated,
        Resuming,
        Stopping,
        Stopped,
        Failed,
        Deleting,
        Deleted,
    ];
    for seed in 1..=256u64 {
        let mut s = Lifecycle::new(SandboxId::generate(), 0);
        let mut x = seed;
        for time in 1..=128 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let r = match x % 32 {
                0 => s.request(Kind::Delete, s.metadata.resource_version, time),
                1 => s.request(Kind::Hibernate, s.metadata.resource_version, time),
                2 => s.request(Kind::Resume, s.metadata.resource_version, time),
                _ => s.observe(
                    if x % 7 == 0 {
                        Generation::FIRST
                    } else {
                        s.metadata.generation
                    },
                    s.fence,
                    phases[((x >> 24) as usize) % phases.len()],
                    time,
                ),
            };
            if let Ok(next) = r {
                if s.desired_state == Desired::Deleted {
                    assert_eq!(next.desired_state, Desired::Deleted, "seed {seed}")
                }
                if s.status.phase == Deleted {
                    assert_eq!(s, next, "seed {seed}")
                }
                if next.status.phase != s.status.phase {
                    assert!(legal(s.status.phase, next.status.phase), "seed {seed}")
                }
                if s != next {
                    assert!(
                        next.metadata.resource_version > s.metadata.resource_version,
                        "seed {seed}"
                    )
                }
                s = next;
            }
        }
    }
}
