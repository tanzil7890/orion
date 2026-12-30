//! Exercise the public store against damaged local files and failed transfers.
#![cfg(unix)]

use orion_artifacts::{Descriptor, MediaType, Store};
use orion_cas::{Cas, Limits};
use orion_domain::{OrganizationId, ProjectId, Scope};
use orion_errors::Code;
use std::{
    fs::{self, Permissions},
    io::{self, Read},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const DATA: &[u8; 64] = &[7; 64];
const ONE: Limits = Limits {
    max_objects: 1,
    max_bytes: 64,
    reserve_bytes: 0,
};

fn fixture(limits: Limits) -> (TempDir, Cas) {
    let root = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let scope = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    let store = Cas::open(root.path(), scope, limits).unwrap();
    (root, store)
}

fn descriptor() -> Descriptor {
    Descriptor::of(DATA, MediaType::Memory).unwrap()
}

fn partition(root: &TempDir) -> PathBuf {
    fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap()
}

fn publish(root: &TempDir, store: &Cas) -> PathBuf {
    drop(store.put(&descriptor(), &mut &DATA[..]).unwrap());
    let partition = partition(root);
    assert_eq!(
        partition.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    let file = partition.join(descriptor().digest().to_string());
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o400);
    file
}

#[test]
fn matching_bytes_and_mode_cannot_authorize_external_links() {
    for hard_link in [false, true] {
        let (root, store) = fixture(ONE);
        let blob = publish(&root, &store);
        let outside = tempfile::tempdir().unwrap();
        let original = outside.path().join("original");
        fs::rename(&blob, &original).unwrap();
        if hard_link {
            fs::hard_link(&original, &blob).unwrap();
        } else {
            symlink(&original, &blob).unwrap();
        }
        assert_eq!(store.get(&descriptor()).err(), Some(Code::Forbidden));
        assert_eq!(
            Cas::open(root.path(), store.scope(), ONE).err(),
            Some(Code::Forbidden)
        );
        assert_eq!(fs::read(&original).unwrap(), DATA.as_slice());
        assert_eq!(
            original.metadata().unwrap().permissions().mode() & 0o777,
            0o400
        );
    }
}

fn damage(file: &Path, bytes: &[u8]) {
    fs::set_permissions(file, Permissions::from_mode(0o600)).unwrap();
    fs::write(file, bytes).unwrap();
    fs::set_permissions(file, Permissions::from_mode(0o400)).unwrap();
}

fn check_quarantine(store: &Cas, bytes: u64) {
    let usage = store.usage().unwrap();
    assert_eq!((usage.objects, usage.bytes), (0, 0));
    assert_eq!(
        (usage.quarantined_objects, usage.quarantined_bytes),
        (1, bytes)
    );
    assert_eq!(store.get(&descriptor()).err(), Some(Code::NotFound));
    assert_eq!(store.evict_to(0).unwrap().quarantined_objects, 1);
    assert_eq!(
        store.put(&descriptor(), &mut &DATA[..]).err(),
        Some(Code::ResourceExhausted)
    );
    let purged = store.purge_quarantine().unwrap();
    assert_eq!(
        (purged.quarantined_objects, purged.quarantined_bytes),
        (0, 0)
    );
    drop(store.put(&descriptor(), &mut &DATA[..]).unwrap());
}

#[test]
fn get_quarantines_same_size_corruption_before_returning_a_pin() {
    let (root, store) = fixture(ONE);
    let file = publish(&root, &store);
    damage(&file, &[8; 64]);
    assert_eq!(
        store.get(&descriptor()).err(),
        Some(Code::IncompatibleTemplate)
    );
    check_quarantine(&store, 64);
}

#[test]
fn reopening_quarantines_truncated_bytes_before_first_get() {
    let (root, store) = fixture(ONE);
    let file = publish(&root, &store);
    let scope = store.scope();
    drop(store);
    damage(&file, &DATA[..32]);
    let reopened = Cas::open(root.path(), scope, ONE).unwrap();
    check_quarantine(&reopened, 32);
}

#[test]
fn caller_size_mismatch_does_not_quarantine_an_intact_blob() {
    let (root, store) = fixture(ONE);
    publish(&root, &store);
    let wrong = Descriptor::new(descriptor().digest(), 63, MediaType::Memory).unwrap();
    assert_eq!(store.get(&wrong).err(), Some(Code::IncompatibleTemplate));
    assert_eq!(store.usage().unwrap().quarantined_objects, 0);
    let mut bytes = Vec::new();
    store
        .get(&descriptor())
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, DATA.as_slice());
}

struct FailedRead;
impl Read for FailedRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("fixture transfer failed"))
    }
}

fn rejected(root: &TempDir, store: &Cas, input: &mut dyn Read, expected: Code) {
    assert_eq!(store.put(&descriptor(), input).err(), Some(expected));
    // Inspect before inventory can reclaim any abandoned staging file.
    assert_eq!(fs::read_dir(partition(root)).unwrap().count(), 0);
    let usage = store.usage().unwrap();
    assert_eq!((usage.objects, usage.bytes), (0, 0));
    assert_eq!((usage.staged_objects, usage.staged_bytes), (0, 0));
    assert_eq!((usage.quarantined_objects, usage.quarantined_bytes), (0, 0));
    assert_eq!(store.get(&descriptor()).err(), Some(Code::NotFound));
}

#[test]
fn failed_transfers_release_staging_and_never_publish_partial_data() {
    let (root, store) = fixture(ONE);
    rejected(
        &root,
        &store,
        &mut DATA[..32].chain(FailedRead),
        Code::Unavailable,
    );
    for mut source in [&DATA[..63], &[7; 65][..], &[8; 64][..]] {
        rejected(&root, &store, &mut source, Code::IncompatibleTemplate);
    }
    publish(&root, &store);
}

#[test]
fn free_space_reserve_cannot_wrap_on_admission() {
    let (root, store) = fixture(Limits {
        reserve_bytes: u64::MAX,
        ..ONE
    });
    rejected(&root, &store, &mut &DATA[..], Code::ResourceExhausted);
}

#[test]
fn reject_permission_drift_and_public_cache_roots() {
    let (root, store) = fixture(ONE);
    let blob = publish(&root, &store);
    for mode in [0o600, 0o500, 0o440, 0o404] {
        fs::set_permissions(&blob, Permissions::from_mode(mode)).unwrap();
        assert_eq!(store.get(&descriptor()).err(), Some(Code::Forbidden));
        assert_eq!(
            Cas::open(root.path(), store.scope(), ONE).err(),
            Some(Code::Forbidden)
        );
    }
    fs::set_permissions(&blob, Permissions::from_mode(0o400)).unwrap();
    fs::set_permissions(root.path(), Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        Cas::open(root.path(), store.scope(), ONE).err(),
        Some(Code::Forbidden)
    );
}
