use orion_artifacts::Digest;
use orion_domain::{OrganizationId, ProjectId, Scope};
use orion_image::{MAX_ENVELOPE, fixture, verify};
use rustix::fs::{CWD, Mode, mkfifoat};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_image-inspector");

struct Example {
    _temp: TempDir,
    key: PathBuf,
    envelope: PathBuf,
    scope: Scope,
    revision: Digest,
}

impl Example {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let scope = Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        };
        let (public, bytes) = fixture(scope, "flash-v2", 1);
        let revision = verify(&bytes, &public, scope).unwrap().revision();
        let key = root.join("public.hex");
        let envelope = root.join("template.json");
        fs::write(&key, hex::encode(public)).unwrap();
        fs::write(&envelope, bytes).unwrap();
        Self {
            _temp: temp,
            key,
            envelope,
            scope,
            revision,
        }
    }

    fn run(&self, scope: Scope, revision: Digest, key: &Path, envelope: &Path) -> Output {
        Command::new(BIN)
            .args([
                scope.org.to_string(),
                scope.project.to_string(),
                revision.to_string(),
            ])
            .args([key, envelope])
            .output()
            .unwrap()
    }

    fn check(&self) -> Output {
        self.run(self.scope, self.revision, &self.key, &self.envelope)
    }
}

fn refused(result: Output) {
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert_eq!(result.stderr, b"Template metadata verification failed\n");
}

#[test]
fn disclose_only_authenticated_metadata() {
    let ex = Example::new();
    let out = ex.check();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let (public, bytes) = fixture(ex.scope, "flash-v2", 1);
    let signed = verify(&bytes, &public, ex.scope).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({
            "verified": "template_metadata", "version":1,
            "name": "flash-v2", "sequence": 1,
            "revision": ex.revision, "backend": "flash.v2",
            "architecture": "x86_64", "channel": "private-development",
            "component_digest": signed.image(), "snapshot_digest": signed.snapshot(),
            "evidence": signed.manifest().evidence,
        })
    );
    let usage = Command::new(BIN).output().unwrap();
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stdout.is_empty());
    assert!(usage.stderr.starts_with(b"Usage\n"));
}

#[test]
fn require_independent_scope_revision_key_and_exact_signed_bytes() {
    let ex = Example::new();
    for scope in [
        Scope {
            org: OrganizationId::generate(),
            ..ex.scope
        },
        Scope {
            project: ProjectId::generate(),
            ..ex.scope
        },
    ] {
        refused(ex.run(scope, ex.revision, &ex.key, &ex.envelope));
    }
    let (public, next) = fixture(ex.scope, "flash-v2", 2);
    let revision = verify(&next, &public, ex.scope).unwrap().revision();
    refused(ex.run(ex.scope, revision, &ex.key, &ex.envelope));
    for key in [
        String::new(),
        "ff".repeat(32),
        "x".repeat(64),
        hex::encode_upper(public),
        format!("{}\n", hex::encode(public)),
    ] {
        fs::write(&ex.key, key).unwrap();
        refused(ex.check());
    }
    fs::write(&ex.key, hex::encode(public)).unwrap();
    let original = fs::read_to_string(&ex.envelope).unwrap();
    for altered in [
        original.replace("flash-v2", "flash-v3"),
        format!("{original}\n"),
        "x".repeat(MAX_ENVELOPE + 1),
        String::from("secret-canary"),
        String::new(),
    ] {
        fs::write(&ex.envelope, altered).unwrap();
        refused(ex.check());
    }
}

#[test]
fn reject_links_at_any_depth_and_special_files_in_both_positions() {
    let ex = Example::new();
    let root = ex.key.parent().unwrap();
    let fifo = root.join("fifo");
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR).unwrap();
    let alias = root.join("alias");
    symlink(root, &alias).unwrap();
    for path in [&ex.key, &ex.envelope] {
        let linked = path.with_extension("alias");
        symlink(path, &linked).unwrap();
        let nested = alias.join(path.file_name().unwrap());
        for bad in [root, &fifo, &linked, &nested] {
            if path == &ex.key {
                refused(ex.run(ex.scope, ex.revision, bad, &ex.envelope));
            } else {
                refused(ex.run(ex.scope, ex.revision, &ex.key, bad));
            }
        }
        let other = path.with_extension("hard");
        fs::hard_link(path, &other).unwrap();
        refused(ex.check());
        fs::remove_file(other).unwrap();
        assert!(ex.check().status.success());
    }
}
