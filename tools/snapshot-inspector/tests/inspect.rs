use orion_artifacts::{Descriptor, MAX_MANIFEST, MediaType};
use rustix::fs::{CWD, Mode, mkfifoat};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Output},
};

const BINARY: &str = env!("CARGO_BIN_EXE_snapshot-inspector");
const EXPECTATION: &str = "tests/expectation.json";
const GOLDEN: &str = "../../tests/contract/snapshot-format/v1.json";

fn run(expected: &Path, envelope: &Path) -> Output {
    Command::new(BINARY)
        .args([expected, envelope])
        .output()
        .unwrap()
}

fn refused(output: Output, message: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, format!("{message}\n").as_bytes());
}

#[test]
fn only_prints_public_metadata() {
    let output = run(Path::new(EXPECTATION), Path::new(GOLDEN));
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        summary,
        json!({
            "snapshot_format_version": 1, "runtime_backend": "flash", "runtime_backend_version": "0.20.0",
            "memory_chunks": 1, "filesystem_chunks": 1, "declared_bytes": 120,
            "manifest_digest": "sha256:8fecb27c59b9dba0c814e75bd422934ef3f1cbfa72ee370b0031cff7215eb5dd"
        })
    );
    let output = Command::new(BINARY).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.starts_with(b"Usage\n"));
}

#[test]
fn compare_independent_expectations_before_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("private-input");
    let original: Value = serde_json::from_slice(&fs::read(EXPECTATION).unwrap()).unwrap();
    for (field, replacement, error) in [
        ("/capture/fence", json!(2), "Manifest verification failed"),
        (
            "/public_key",
            json!("ff".repeat(32)),
            "Manifest verification failed",
        ),
        ("/public_key", json!("private"), "Invalid public key"),
        (
            "/descriptor/size",
            json!(1943),
            "Manifest descriptor mismatch",
        ),
        (
            "/descriptor/digest",
            original["capture"]["policy_digest"].clone(),
            "Manifest descriptor mismatch",
        ),
        (
            "/descriptor",
            json!(Descriptor::of(&[0; 50], MediaType::Memory).unwrap()),
            "Expected a manifest descriptor",
        ),
    ] {
        let mut wrong = original.clone();
        *wrong.pointer_mut(field).unwrap() = replacement;
        fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
        refused(run(&path, Path::new(GOLDEN)), error);
    }
    let altered = fs::read_to_string(GOLDEN)
        .unwrap()
        .replace("test-wrap-1", "test-wrap-2");
    fs::write(&path, altered).unwrap();
    refused(
        run(Path::new(EXPECTATION), &path),
        "Manifest verification failed",
    );
}

#[test]
fn refuse_links_special_files_and_oversized_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let fifo = root.join("fifo");
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR).unwrap();
    let oversized = root.join("oversized");
    fs::write(&oversized, vec![0; MAX_MANIFEST as usize + 1]).unwrap();
    let link = root.join("link");
    symlink(Path::new(GOLDEN).canonicalize().unwrap(), &link).unwrap();
    let alias = root.join("alias");
    symlink(&root, &alias).unwrap();
    fs::copy(GOLDEN, root.join("valid")).unwrap();
    for bad in [&root, &fifo, &oversized, &link, &alias.join("valid")] {
        refused(run(bad, Path::new(GOLDEN)), "Cannot read expectation");
        refused(run(Path::new(EXPECTATION), bad), "Cannot read envelope");
    }
}
