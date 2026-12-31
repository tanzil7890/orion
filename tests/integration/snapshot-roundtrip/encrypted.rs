//! Exercise the broker's one-use checkpoint boundary with synthetic bytes.
use crate::{CheckpointContext, Lineage, RestoreCheck, SafePoint, fixture::capture};
use orion_artifacts::{Descriptor, Digest, MediaType, Store};
use orion_cas::{Cas, Limits};
use orion_crypto::{DataKey, DevelopmentKeys, KeyProvider};
use orion_domain::{Generation, OrganizationId, ProjectId, SandboxId};
use orion_errors::{Code, Result};
use ring::signature::KeyPair;
use serde_json::Value;
use std::{
    fs::{self, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use tempfile::TempDir;

const IMAGE: &[u8] = b"private machine memory marker";
const WORKSPACE: &[u8] = b"private workspace marker";

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn context(generation: u64) -> CheckpointContext {
    let source = capture();
    CheckpointContext {
        scope: source.scope,
        sandbox_id: source.sandbox_id,
        generation: Generation::new(generation).unwrap(),
        fence: source.fence,
        template_digest: source.template_digest,
        policy_digest: source.policy_digest,
        eligibility_digest: source.eligibility_digest,
        cpu_compatibility_domain: source.cpu_compatibility_domain,
    }
}

fn point() -> SafePoint {
    SafePoint::acquire(context(7), WORKSPACE.to_vec(), deadline()).unwrap()
}

fn root() -> TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn committed() -> TempDir {
    let root = root();
    let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
    Lineage::open(root.path())
        .unwrap()
        .commit(point(), IMAGE.to_vec(), &keys, keys.signer(), || Ok(()))
        .unwrap();
    root
}

// Count requests, including failed requests, at the provider boundary.
struct Provider {
    keys: DevelopmentKeys,
    requests: AtomicUsize,
}

impl Provider {
    fn reopen() -> Self {
        Self {
            keys: DevelopmentKeys::new(&[7; 32]).unwrap(),
            requests: AtomicUsize::new(0),
        }
    }

    fn check(&self) -> RestoreCheck<'_> {
        RestoreCheck {
            destination: context(9),
            workspace: WORKSPACE,
            keys: self,
            public_key: self.keys.signer().public_key().as_ref(),
            deadline: deadline(),
        }
    }
}

impl KeyProvider for Provider {
    fn key_id(&self) -> &str {
        self.keys.key_id()
    }
    fn wrap(&self, key: &DataKey, aad: &[u8]) -> Result<[u8; 60]> {
        self.keys.wrap(key, aad)
    }
    fn unwrap(&self, id: &str, wrapped: &[u8], aad: &[u8]) -> Result<DataKey> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        self.keys.unwrap(id, wrapped, aad)
    }
}

fn published(root: &Path) -> [PathBuf; 4] {
    let scope = capture().scope;
    let dir = root.join("checkpoint");
    let origin = dir.join(format!("origin-{}-{}", scope.org, scope.project));
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&origin).unwrap().count(), 3);
    let ready = dir.join("ready");
    let receipt: Value = serde_json::from_slice(&fs::read(&ready).unwrap()).unwrap();
    let object = |d: &Value| {
        let descriptor: Descriptor = serde_json::from_value(d.clone()).unwrap();
        origin.join(descriptor.digest().to_string())
    };
    let manifest = object(&receipt["manifest"]);
    let envelope: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let part = |kind: &str| object(&envelope["manifest"][kind][0]["descriptor"]);
    [
        ready,
        manifest,
        part("memory_artifacts"),
        part("filesystem_artifacts"),
    ]
}

// Frozen once from committed() with the public synthetic test root. Never
// re-sign or re-encrypt here: the reader must still understand the original
// receipt, envelope, key derivation and associated data for both chunks.
const FROZEN: &[u8] = include_bytes!("../../contract/snapshot-format/encrypted-v1.json");

#[test]
fn restore_frozen_encrypted_v1() {
    restore_fixture(FROZEN);
}

fn restore_fixture(input: &[u8]) {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Frozen {
        ready: String,
        envelope: String,
        memory: String,
        workspace: String,
    }
    let frozen: Frozen = serde_json::from_slice(input).unwrap();
    let root = root();
    let dir = root.path().join("checkpoint");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let limits = Limits {
        max_objects: 3,
        max_bytes: 4096,
        reserve_bytes: 0,
    };
    let origin = Cas::open_store(&dir, capture().scope, limits).unwrap();
    let put = |kind, mut bytes: &[u8]| {
        let descriptor = Descriptor::of(bytes, kind).unwrap();
        origin.put(&descriptor, &mut bytes).unwrap();
    };
    put(MediaType::Memory, &hex::decode(frozen.memory).unwrap());
    put(
        MediaType::Filesystem,
        &hex::decode(frozen.workspace).unwrap(),
    );
    put(MediaType::Manifest, frozen.envelope.as_bytes());
    drop(origin);
    fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(dir.join("ready"))
        .unwrap()
        .write_all(frozen.ready.as_bytes())
        .unwrap();

    let provider = Provider::reopen();
    let mut lease = Lineage::open(root.path()).unwrap();
    let image = lease.restore(&provider.check(), || Ok(())).unwrap();
    assert_eq!(image.as_slice(), IMAGE);
    assert_eq!(provider.requests.load(Ordering::Relaxed), 1);
}

#[test]
fn restart_requires_authorization_and_consumes_before_returning_the_image() {
    let root = committed();
    for path in published(root.path()) {
        let bytes = fs::read(path).unwrap();
        for marker in [IMAGE, WORKSPACE] {
            assert!(!bytes.windows(marker.len()).any(|w| w == marker));
        }
    }
    let provider = Provider::reopen();
    let check = provider.check();
    let mut lease = Lineage::open(root.path()).unwrap();
    assert_eq!(Lineage::open(root.path()).err(), Some(Code::Conflict));
    let ready = root.path().join("checkpoint/ready");
    let original = fs::read(&ready).unwrap();
    assert_eq!(
        lease.commit(point(), vec![1], &provider, provider.keys.signer(), || {
            panic!("duplicate publication")
        }),
        Err(Code::Conflict)
    );
    assert_eq!(
        lease.restore(&check, || Err(Code::Forbidden)).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(fs::read(ready).unwrap(), original);
    assert_eq!(lease.restore(&check, || Ok(())).unwrap().as_slice(), IMAGE);
    assert!(!root.path().join("checkpoint").exists());
    drop(lease);
    let mut reopened = Lineage::open(root.path()).unwrap();
    assert_eq!(
        reopened.restore(&check, || panic!("replayed")).err(),
        Some(Code::NotFound)
    );
}

#[test]
fn handoff_checks_exact_receipt_and_both_fences_before_one_use_release() {
    let root = root();
    let provider = Provider::reopen();
    let mut lease = Lineage::open(root.path()).unwrap();
    let digest = lease
        .commit_evidence(
            point(),
            IMAGE.to_vec(),
            &provider,
            provider.keys.signer(),
            || Ok(()),
        )
        .unwrap();
    let ready = root.path().join("checkpoint/ready");
    assert_eq!(digest, Digest::of(&fs::read(&ready).unwrap()));
    let exact = *digest.as_bytes();
    let source = context(7).fence;
    let destination = || {
        let mut check = provider.check();
        check.destination.fence = source.next().unwrap();
        check
    };
    for (check, evidence) in [(provider.check(), exact), (destination(), [0; 32])] {
        assert_eq!(
            lease
                .restore_handoff(check, source, evidence, || panic!("invalid transfer"))
                .err(),
            Some(Code::StaleFence)
        );
    }
    assert_eq!(provider.requests.load(Ordering::Relaxed), 0);
    assert_eq!(
        lease
            .restore_handoff(destination(), source, exact, || Err(Code::Forbidden))
            .err(),
        Some(Code::Forbidden)
    );
    assert!(ready.is_file());
    let image = lease
        .restore_handoff(destination(), source, exact, || Ok(()))
        .unwrap();
    assert_eq!(image.as_slice(), IMAGE);
    assert!(!ready.exists());
    assert!(
        lease
            .restore_handoff(destination(), source, exact, || panic!("replay"))
            .is_err()
    );
}

#[test]
fn rejected_publication_never_exposes_a_checkpoint() {
    let root = root();
    let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
    let mut lease = Lineage::open(root.path()).unwrap();
    assert_eq!(
        SafePoint::acquire(context(7), WORKSPACE.to_vec(), Instant::now()).err(),
        Some(Code::DeadlineExceeded)
    );
    for size in [0, 32 * 1024 + 1] {
        assert_eq!(
            SafePoint::acquire(context(7), vec![0; size], deadline()).err(),
            Some(Code::InvalidArgument)
        );
    }
    // Capture must leave room for both the hibernate and resume generations.
    assert_eq!(
        SafePoint::acquire(context(u64::MAX - 1), WORKSPACE.to_vec(), deadline()).err(),
        Some(Code::ResourceExhausted)
    );
    assert_eq!(
        lease.commit(point(), IMAGE.to_vec(), &keys, keys.signer(), || {
            assert!(root.path().join("checkpoint.pending/ready").is_file());
            assert!(!root.path().join("checkpoint").exists());
            Err(Code::Forbidden)
        }),
        Err(Code::Forbidden)
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn live_identity_and_deadline_are_checked_before_key_release() {
    let root = committed();
    let mut lease = Lineage::open(root.path()).unwrap();
    let provider = Provider::reopen();
    let mut expired = provider.check();
    expired.deadline = Instant::now();
    assert_eq!(
        lease.restore(&expired, || panic!("expired")).err(),
        Some(Code::DeadlineExceeded)
    );
    let mutations: &[fn(&mut CheckpointContext)] = &[
        |c| c.scope.org = OrganizationId::generate(),
        |c| c.scope.project = ProjectId::generate(),
        |c| c.sandbox_id = SandboxId::generate(),
        |c| c.generation = Generation::FIRST,
        |c| c.generation = Generation::new(8).unwrap(),
        |c| c.generation = Generation::new(10).unwrap(),
        |c| c.fence = c.fence.next().unwrap(),
        |c| c.cpu_compatibility_domain = Digest::of(b"another host"),
        |c| c.template_digest = Digest::of(b"another template"),
        |c| c.policy_digest = Digest::of(b"changed policy"),
        |c| c.eligibility_digest = Digest::of(b"changed eligibility"),
    ];
    for mutate in mutations {
        let mut check = provider.check();
        mutate(&mut check.destination);
        assert!(lease.restore(&check, || panic!("ineligible")).is_err());
    }
    let other = DevelopmentKeys::new(&[8; 32]).unwrap();
    let mut check = provider.check();
    check.public_key = other.signer().public_key().as_ref();
    assert_eq!(
        lease.restore(&check, || panic!("wrong signer")).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(provider.requests.load(Ordering::Relaxed), 0);
    assert_eq!(
        lease
            .restore(&provider.check(), || Ok(()))
            .unwrap()
            .as_slice(),
        IMAGE
    );
    assert_eq!(provider.requests.load(Ordering::Relaxed), 1);
}

#[test]
fn wrong_provider_and_equal_length_workspace_drift_do_not_consume() {
    let root = committed();
    let mut lease = Lineage::open(root.path()).unwrap();
    let provider = Provider::reopen();
    let other = DevelopmentKeys::new(&[8; 32]).unwrap();
    let mut check = provider.check();
    check.keys = &other;
    assert_eq!(
        lease.restore(&check, || panic!("wrong provider")).err(),
        Some(Code::IncompatibleTemplate)
    );
    let mut changed = WORKSPACE.to_vec();
    changed[0] ^= 1;
    let mut check = provider.check();
    check.workspace = &changed;
    assert_eq!(
        lease.restore(&check, || panic!("drift")).err(),
        Some(Code::IncompatibleTemplate)
    );
    assert_eq!(
        lease
            .restore(&provider.check(), || Ok(()))
            .unwrap()
            .as_slice(),
        IMAGE
    );
}

#[test]
fn tampering_with_each_published_file_fails_before_key_release() {
    let provider = Provider::reopen();
    // Each trial gets a fresh origin, since a corrupt object may be quarantined.
    for index in 0..4 {
        let root = committed();
        let paths = published(root.path());
        let path = &paths[index];
        let mut bytes = fs::read(path).unwrap();
        if path.ends_with("ready") {
            // Keep the receipt canonical and its signature valid hex.
            let last = bytes.len() - 3;
            assert!(bytes[last].is_ascii_hexdigit());
            bytes[last] = if bytes[last] == b'0' { b'1' } else { b'0' };
        } else {
            bytes[0] ^= 1;
        }
        fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o400)).unwrap();
        let mut lease = Lineage::open(root.path()).unwrap();
        let expected = if path.ends_with("ready") {
            Code::Forbidden
        } else {
            Code::IncompatibleTemplate
        };
        assert_eq!(
            lease
                .restore(&provider.check(), || panic!("tampered"))
                .err(),
            Some(expected)
        );
        assert_eq!(provider.requests.load(Ordering::Relaxed), 0);
    }
}

// Entirely separate from the large local workload. Time HTTPS to a fixed
// public Orion fixture, then verify exact pinned bytes before importing.
#[test]
#[ignore = "manual HTTPS benchmark of the public synthetic Orion fixture"]
fn remote_fixture_benchmark() {
    const URL: &str = concat!(
        "https://raw.githubusercontent.com/tanzil7890/orion/",
        "d2dbcc239c7d4f762f33b2f3c7e3986a9505c4bb/",
        "tests/contract/snapshot-format/encrypted-v1.json"
    );
    let mut fetch = Vec::new();
    let mut total = Vec::new();
    for _ in 0..31 {
        let start = Instant::now();
        let response = std::process::Command::new("curl")
            .args([
                "--disable",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--connect-timeout",
                "5",
                "--max-time",
                "12",
                "--max-filesize",
                "4096",
                "--fail",
                "--silent",
                "--show-error",
                URL,
            ])
            .output()
            .unwrap();
        assert!(response.status.success(), "HTTPS fixture fetch failed");
        assert!(response.stdout == FROZEN, "unexpected fixture bytes");
        fetch.push(start.elapsed().as_nanos());
        restore_fixture(&response.stdout);
        total.push(start.elapsed().as_nanos());
    }
    for (path, ns) in [("https_fetch", fetch), ("https_and_restore", total)] {
        crate::snapshot_restore::report(path, ns, IMAGE.len(), WORKSPACE.len());
    }
}
