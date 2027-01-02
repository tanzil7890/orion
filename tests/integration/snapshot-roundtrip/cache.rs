//! Signed metadata and opaque byte transfers only. No VM state is restored.
use crate::{PinnedSnapshot, cache_verified, fixture::*};
use orion_artifacts::{Descriptor, MediaType, Store};
use orion_cas::{Cas, Limits, Pin};
use orion_domain::{ProjectId, Scope};
use orion_errors::{Code, Result};
use ring::signature::KeyPair;
use std::{
    fs::{self, Permissions},
    io::{Cursor, Read},
    os::unix::fs::PermissionsExt,
    sync::Mutex,
};
use tempfile::TempDir;

const GOLDEN: &[u8] = include_bytes!("../../contract/snapshot-format/v1.json");
const LIMITS: Limits = Limits {
    max_objects: 3,
    max_bytes: 4096,
    reserve_bytes: 0,
};

fn local() -> (TempDir, Cas) {
    let root = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Cas::open(root.path(), capture().scope, LIMITS).unwrap();
    (root, store)
}

fn descriptor(bytes: &[u8]) -> Descriptor {
    Descriptor::of(bytes, MediaType::Manifest).unwrap()
}

fn load(origin: &impl Store, cache: &Cas) -> Result<PinnedSnapshot<Pin>> {
    cache_verified(
        origin,
        cache,
        &descriptor(GOLDEN),
        key().public_key().as_ref(),
        &capture(),
    )
}

// Read-only fault injection. Record attempts to fetch untrusted references.
struct Origin {
    manifest: Vec<u8>,
    filesystem: Vec<u8>,
    requests: Mutex<Vec<MediaType>>,
}

impl Origin {
    fn new() -> Self {
        Self {
            manifest: GOLDEN.to_vec(),
            filesystem: vec![2; 60],
            requests: Mutex::default(),
        }
    }
    fn requests(&self) -> Vec<MediaType> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

impl Store for Origin {
    type Reader = Cursor<Vec<u8>>;
    fn scope(&self) -> Scope {
        capture().scope
    }
    fn get(&self, d: &Descriptor) -> Result<Self::Reader> {
        self.requests.lock().unwrap().push(d.media_type());
        if self.manifest.is_empty() {
            return Err(Code::Unavailable);
        }
        Ok(Cursor::new(match d.media_type() {
            MediaType::Manifest => self.manifest.clone(),
            MediaType::Memory => vec![1; 60],
            MediaType::Filesystem => self.filesystem.clone(),
            MediaType::Component | MediaType::WarmTemplate => {
                return Err(Code::IncompatibleTemplate);
            }
        }))
    }
    fn put(&self, _: &Descriptor, _: &mut dyn Read) -> Result<Self::Reader> {
        panic!("a read cannot mutate the origin")
    }
}

fn check(snapshot: &mut PinnedSnapshot<Pin>) {
    assert_eq!(snapshot.verified().manifest(), &manifest());
    let mut results = Vec::new();
    for (artifact, reader) in snapshot.readers() {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        results.push((artifact.descriptor.media_type(), bytes));
    }
    assert_eq!(
        results,
        [
            (MediaType::Memory, vec![1; 60]),
            (MediaType::Filesystem, vec![2; 60])
        ]
    );
}

#[test]
fn fully_pinned_fill_and_offline_hit_retain_every_byte() {
    let (root, cache) = local();
    let source = Cas::open_store(root.path(), capture().scope, LIMITS).unwrap();
    let fixture = manifest();
    source
        .put(&fixture.memory_artifacts[0].descriptor, &mut &[1; 60][..])
        .unwrap();
    source
        .put(
            &fixture.filesystem_artifacts[0].descriptor,
            &mut &[2; 60][..],
        )
        .unwrap();
    source.put(&descriptor(GOLDEN), &mut &GOLDEN[..]).unwrap();
    let mut cold = load(&source, &cache).unwrap();
    assert_eq!(source.evict_to(0).unwrap().objects, 0);
    check(&mut cold);
    let peer = Cas::open(root.path(), capture().scope, LIMITS).unwrap();
    assert_eq!(peer.evict_to(0).unwrap().objects, 3);
    let mut offline = Origin::new();
    offline.manifest.clear();
    let mut hit = load(&offline, &cache).unwrap();
    assert!(offline.requests().is_empty());
    drop(cold);
    drop(cache);
    check(&mut hit);
    assert_eq!(peer.evict_to(0).unwrap().objects, 3);
    drop(hit);
    assert_eq!(peer.evict_to(0).unwrap().objects, 0);
}

#[test]
fn check_scope_before_io_and_authenticate_before_fetching_chunks() {
    let (root, cache) = local();
    let mut source = Origin::new();
    let other = Scope {
        project: ProjectId::generate(),
        ..capture().scope
    };
    let foreign = Cas::open(root.path(), other, LIMITS).unwrap();
    assert_eq!(load(&source, &foreign).err(), Some(Code::Forbidden));
    assert_eq!(load(&foreign, &cache).err(), Some(Code::Forbidden));
    let chunk = manifest().memory_artifacts[0].descriptor;
    assert_eq!(
        cache_verified(
            &source,
            &cache,
            &chunk,
            key().public_key().as_ref(),
            &capture()
        )
        .err(),
        Some(Code::InvalidArgument)
    );
    assert!(source.requests().is_empty());
    let mut expected = capture();
    expected.fence = expected.fence.next().unwrap();
    let d = descriptor(GOLDEN);
    let public = key().public_key().as_ref().to_vec();
    assert_eq!(
        cache_verified(&source, &cache, &d, &public, &expected).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(source.requests(), [MediaType::Manifest]);
    assert_eq!(
        cache_verified(&source, &cache, &d, &[1; 32], &capture()).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(source.requests(), [MediaType::Manifest]);
    source.manifest.push(0);
    assert_eq!(
        load(&source, &cache).err(),
        Some(Code::IncompatibleTemplate)
    );
    assert_eq!(source.requests(), [MediaType::Manifest]);
    assert_eq!(cache.usage().unwrap().objects, 0);
}

#[test]
fn partial_or_corrupt_fill_releases_pins_and_never_publishes_manifest() {
    let (_root, cache) = local();
    let mut corrupt = vec![2; 60];
    corrupt[20] ^= 1;
    for data in [vec![2; 11], vec![2; 59], vec![2; 61], corrupt, vec![3; 60]] {
        let mut source = Origin::new();
        source.filesystem = data;
        assert_eq!(
            load(&source, &cache).err(),
            Some(Code::IncompatibleTemplate)
        );
        assert_eq!(cache.get(&descriptor(GOLDEN)).err(), Some(Code::NotFound));
        assert_eq!(cache.usage().unwrap().objects, 1);
        assert_eq!(cache.evict_to(0).unwrap().objects, 0);
    }
}

#[test]
fn final_admission_cannot_evict_its_own_dependencies() {
    let (root, cache) = local();
    let small = Cas::open(
        root.path(),
        cache.scope(),
        Limits {
            max_objects: 2,
            ..LIMITS
        },
    )
    .unwrap();
    let source = Origin::new();
    assert_eq!(load(&source, &small).err(), Some(Code::ResourceExhausted));
    assert_eq!(small.get(&descriptor(GOLDEN)).err(), Some(Code::NotFound));
    assert_eq!(small.usage().unwrap().objects, 2);
    source.requests();
    check(&mut load(&source, &cache).unwrap());
    assert_eq!(source.requests(), [MediaType::Manifest]);
}

#[test]
fn fail_closed_on_cached_nonce_mismatch_and_damaged_bytes() {
    let (root, cache) = local();
    let mut source = Origin::new();
    let mut signed = manifest();
    let memory = &mut signed.memory_artifacts[0];
    cache.put(&memory.descriptor, &mut &[1; 60][..]).unwrap();
    let digest = memory.descriptor.digest();
    memory.nonce = hex::encode([9; 12]);
    source.manifest = signed.sign(&key()).unwrap();
    let d = descriptor(&source.manifest);
    assert_eq!(
        cache_verified(&source, &cache, &d, key().public_key().as_ref(), &capture()).err(),
        Some(Code::IncompatibleTemplate)
    );
    assert_eq!(source.requests(), [MediaType::Manifest]);
    assert_eq!(cache.get(&d).err(), Some(Code::NotFound));

    let scope = capture().scope;
    let path = root
        .path()
        .join(format!("{}-{}", scope.org, scope.project))
        .join(digest.to_string());
    fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
    fs::write(&path, [9; 60]).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o400)).unwrap();
    source.manifest = GOLDEN.to_vec();
    assert_eq!(
        load(&source, &cache).err(),
        Some(Code::IncompatibleTemplate)
    );
    assert_eq!(source.requests(), [MediaType::Manifest]);
    assert_eq!(cache.usage().unwrap().quarantined_objects, 1);
}
