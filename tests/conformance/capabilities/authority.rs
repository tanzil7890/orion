use super::*;
use orion_domain::{OrganizationId, ProjectId, SandboxId, Scope};
use std::os::unix::fs::symlink;

const CHECKPOINT: [u8; 32] = [77; 32];

fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn source() -> Writer {
    Writer {
        lease: Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST.next().unwrap(),
        },
        assignment: [1; 32],
    }
}

fn next(writer: Writer) -> Writer {
    Writer {
        lease: Lease {
            generation: writer.lease.generation.next().unwrap().next().unwrap(),
            fence: writer.lease.fence.next().unwrap(),
            ..writer.lease
        },
        assignment: [writer.assignment[0] + 1; 32],
    }
}

#[test]
fn broker_restart_only_accepts_one_exact_successor_and_retains_retirement() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let first = source();
    let second = next(first);
    let third = next(second);
    let signer = key(9);
    assert!(Authority::create(base, second, &signer).is_err());
    let mut active = Authority::create(base, first, &signer).unwrap();
    assert!(active.publish(second, CHECKPOINT, &signer).is_err());
    active.publish(first, CHECKPOINT, &signer).unwrap();
    assert!(active.retire(first, &signer).is_err());
    assert_eq!(
        Authority::resume(base, second, CHECKPOINT, &signer).err(),
        Some(Code::Conflict)
    );
    drop(active);

    let signer = key(9);
    assert!(Authority::resume(base, second, CHECKPOINT, &key(8)).is_err());
    assert!(Authority::resume(base, second, [21; 32], &signer).is_err());
    for invalid in [
        first,
        third,
        Writer {
            assignment: first.assignment,
            ..second
        },
        Writer {
            lease: Lease {
                scope: source().lease.scope,
                ..second.lease
            },
            ..second
        },
        Writer {
            lease: Lease {
                sandbox: source().lease.sandbox,
                ..second.lease
            },
            ..second
        },
        Writer {
            lease: Lease {
                generation: first.lease.generation,
                ..second.lease
            },
            ..second
        },
        Writer {
            lease: Lease {
                fence: first.lease.fence,
                ..second.lease
            },
            ..second
        },
    ] {
        assert!(Authority::resume(base, invalid, CHECKPOINT, &signer).is_err());
    }
    let mut transfer = Authority::resume(base, second, CHECKPOINT, &signer).unwrap();
    assert_eq!(transfer.source_fence(), first.lease.fence);
    transfer.advance(second, CHECKPOINT, &signer).unwrap();
    assert!(transfer.advance(second, CHECKPOINT, &signer).is_err());
    assert!(transfer.retire(first, &signer).is_err());
    transfer.publish(second, [55; 32], &signer).unwrap();
    drop(transfer);
    assert!(Authority::resume(base, second, CHECKPOINT, &signer).is_err());
    assert!(Authority::resume(base, third, CHECKPOINT, &signer).is_err());
    let mut last = Authority::resume(base, third, [55; 32], &signer).unwrap();
    last.advance(third, [55; 32], &signer).unwrap();
    last.retire(third, &signer).unwrap();
    drop(last);
    assert!(Authority::create(base, first, &signer).is_err());
    assert!(Authority::resume(base, third, [55; 32], &signer).is_err());
}

#[test]
fn crash_after_fence_advance_does_not_release_again_even_with_original_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let first = source();
    let second = next(first);
    let signer = key(7);
    let mut original = Authority::create(base, first, &signer).unwrap();
    original.publish(first, CHECKPOINT, &signer).unwrap();
    drop(original);
    std::thread::scope(|scope| {
        let mut winner = Authority::resume(base, second, CHECKPOINT, &signer).unwrap();
        let loser = scope.spawn(|| Authority::resume(base, second, CHECKPOINT, &signer));
        assert_eq!(loser.join().unwrap().err(), Some(Code::Conflict));
        winner.advance(second, CHECKPOINT, &signer).unwrap();
    });
    assert!(Authority::create(base, first, &signer).is_err());
    assert!(Authority::resume(base, second, CHECKPOINT, &signer).is_err());
    assert!(Authority::resume(base, next(second), CHECKPOINT, &signer).is_err());
}

#[test]
fn interrupted_transition_quarantines_the_previous_signed_record() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let first = source();
    let signer = key(7);
    let mut active = Authority::create(base, first, &signer).unwrap();
    active.publish(first, CHECKPOINT, &signer).unwrap();
    let pending = active.path.join(PENDING);
    fs::write(&pending, b"interrupted").unwrap();
    drop(active);
    assert_eq!(
        Authority::resume(base, next(first), CHECKPOINT, &signer).err(),
        Some(Code::OutcomeUnknown)
    );
    assert!(pending.exists());
}

#[test]
fn forged_missing_replaced_or_linked_register_never_reinitializes() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let first = source();
    let signer = key(6);
    let mut original = Authority::create(base, first, &signer).unwrap();
    original.publish(first, CHECKPOINT, &signer).unwrap();
    let path = original.path.join(RECORD);
    drop(original);
    let blocked = || {
        assert!(Authority::create(base, first, &signer).is_err());
        assert!(Authority::resume(base, next(first), CHECKPOINT, &signer).is_err());
    };
    let saved = base.join("saved");
    fs::rename(&path, &saved).unwrap();
    blocked();
    symlink(&saved, &path).unwrap();
    blocked();
    fs::remove_file(&path).unwrap();
    fs::hard_link(&saved, &path).unwrap();
    blocked();
    fs::remove_file(&path).unwrap();
    let mut bytes = fs::read(saved).unwrap();
    bytes[0] ^= 1;
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .create_new(true)
        .write(true)
        .mode(0o400)
        .open(&path)
        .unwrap()
        .write_all(&bytes)
        .unwrap();
    blocked();
}
