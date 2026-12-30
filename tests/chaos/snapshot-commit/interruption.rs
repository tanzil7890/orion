use super::*;
use orion_artifacts::{Descriptor, MediaType, Store};
use std::{
    env,
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    process::{self, Command},
};

fn root() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn scope() -> Scope {
    crate::fixture::capture().scope
}

fn prepare(store: &Cas) -> Result<Vec<u8>> {
    let d = Descriptor::of(b"contents", MediaType::Manifest)?;
    drop(store.put(&d, &mut &b"contents"[..])?);
    Ok(b"receipt".to_vec())
}

fn verify(store: &Cas, bytes: &[u8]) -> Result<Vec<u8>> {
    assert_eq!(bytes, b"receipt");
    let d = Descriptor::of(b"contents", MediaType::Manifest)?;
    let mut data = Vec::new();
    store.get(&d)?.read_to_end(&mut data).map_err(io)?;
    Ok(data)
}

#[test]
fn interrupted_before_rename_is_invisible_and_recoverable() {
    const CHILD: &str = "ORION_TEST_INTERRUPTED_PUBLISH";
    if let Some(path) = env::var_os(CHILD) {
        let mut owner = Lineage::open(path.as_ref()).unwrap();
        owner
            .publish(scope(), prepare, || process::exit(85))
            .unwrap();
        panic!("publication skipped authorization");
    }
    let root = root();
    let status = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "local::tests::interrupted_before_rename_is_invisible_and_recoverable",
        ])
        .env(CHILD, root.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(85));
    assert!(root.path().join(PENDING).join(READY).is_file());
    assert!(!root.path().join(CHECKPOINT).exists());
    let mut recovered = Lineage::open(root.path()).unwrap();
    assert!(recovered.consume(scope(), verify, || Ok(())).is_err());
    recovered.publish(scope(), prepare, || Ok(())).unwrap();
    assert!(!root.path().join(PENDING).exists());
    assert_eq!(
        recovered.consume(scope(), verify, || Ok(())).unwrap(),
        b"contents"
    );
}

#[test]
fn ownership_no_clobber_reauthorization_and_single_use() {
    let root = root();
    let mut owner = Lineage::open(root.path()).unwrap();
    assert_eq!(Lineage::open(root.path()).err(), Some(Code::Conflict));
    for name in ["taint", "revoked", "files"] {
        fs::write(root.path().join(name), "preserved").unwrap();
    }
    let deny = || Err(Code::Forbidden);
    assert_eq!(owner.publish(scope(), prepare, deny), Err(Code::Forbidden));
    assert!(!root.path().join(PENDING).exists());
    owner.publish(scope(), prepare, || Ok(())).unwrap();
    assert_eq!(
        owner.publish(scope(), prepare, || Ok(())),
        Err(Code::Conflict)
    );
    assert_eq!(owner.consume(scope(), verify, deny), Err(Code::Forbidden));
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())).unwrap(),
        b"contents"
    );
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())),
        Err(Code::NotFound)
    );
    for name in ["taint", "revoked", "files"] {
        assert_eq!(fs::read(root.path().join(name)).unwrap(), b"preserved");
    }
}

#[test]
fn private_roots_and_legacy_records_cannot_mask_newer_state() {
    let root = root();
    let path = root.path();
    fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(Lineage::open(path).err(), Some(Code::Forbidden));
    fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    symlink(path, path.join("alias")).unwrap();
    assert_eq!(
        Lineage::open(&path.join("alias")).err(),
        Some(Code::Forbidden)
    );
    let mut owner = Lineage::open(path).unwrap();
    assert_eq!(owner.legacy_file().err(), Some(Code::NotFound));
    let state = path.join(LEGACY);
    fs::write(&state, "old").unwrap();
    fs::set_permissions(&state, Permissions::from_mode(0o600)).unwrap();
    assert!(owner.legacy().unwrap());
    assert_eq!(
        owner.publish(scope(), prepare, || Ok(())),
        Err(Code::Conflict)
    );
    fs::hard_link(&state, path.join("link")).unwrap();
    assert_eq!(owner.legacy(), Err(Code::Forbidden));
    fs::remove_file(path.join("link")).unwrap();
    for name in [CHECKPOINT, PENDING] {
        fs::create_dir(path.join(name)).unwrap();
        assert_eq!(owner.legacy(), Err(Code::Forbidden));
        assert!(owner.consume(scope(), verify, || Ok(())).is_err());
        fs::remove_dir(path.join(name)).unwrap();
    }
}

#[test]
fn unsafe_receipt_blocks_delivery_but_not_ownership_for_discard() {
    let root = root();
    let mut owner = Lineage::open(root.path()).unwrap();
    for length in [0, 4097] {
        assert_eq!(
            owner.publish(scope(), |_| Ok(vec![0; length]), || Ok(())),
            Err(Code::InvalidArgument)
        );
    }
    owner.publish(scope(), prepare, || Ok(())).unwrap();
    drop(owner);
    let ready = root.path().join(CHECKPOINT).join(READY);
    let other = root.path().join("original");
    fs::rename(&ready, &other).unwrap();
    symlink(&other, &ready).unwrap();
    let mut owner = Lineage::open(root.path()).unwrap();
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())),
        Err(Code::Forbidden)
    );
    fs::remove_file(&ready).unwrap();
    fs::hard_link(&other, &ready).unwrap();
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())),
        Err(Code::Forbidden)
    );
    assert_eq!(fs::read(other).unwrap(), b"receipt");
}

#[test]
fn reject_oversized_objects_before_scrubbing_or_delivery() {
    let root = root();
    let mut owner = Lineage::open(root.path()).unwrap();
    owner.publish(scope(), prepare, || Ok(())).unwrap();
    let blob = root
        .path()
        .join(CHECKPOINT)
        .join(partition(scope()))
        .join(orion_artifacts::Digest::of(b"contents").to_string());
    fs::set_permissions(&blob, Permissions::from_mode(0o600)).unwrap();
    File::options()
        .write(true)
        .open(&blob)
        .unwrap()
        .set_len(MAX_BLOB + 1)
        .unwrap();
    fs::set_permissions(&blob, Permissions::from_mode(0o400)).unwrap();
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())),
        Err(Code::IncompatibleTemplate)
    );
    // A scrub would have moved this object into quarantine.
    assert!(blob.is_file());
}

#[test]
fn a_live_pin_blocks_removal_and_uncertain_delivery_releases_no_data() {
    let root = root();
    let mut owner = Lineage::open(root.path()).unwrap();
    owner.publish(scope(), prepare, || Ok(())).unwrap();
    let path = root.path().join(CHECKPOINT);
    let store = Cas::open_store(&path, scope(), LIMITS).unwrap();
    let d = Descriptor::of(b"contents", MediaType::Manifest).unwrap();
    let pin = store.get(&d).unwrap();
    assert_eq!(
        owner.consume(scope(), verify, || Ok(())),
        Err(Code::OutcomeUnknown)
    );
    assert!(!path.join(READY).exists());
    drop(pin);
    assert!(store.get(&d).is_ok());
    assert!(owner.consume(scope(), verify, || Ok(())).is_err());
}
