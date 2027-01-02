//! Authenticate template metadata offline. Never fetch an artifact, load
//! guest bytes, issue a signature or infer publication from a valid envelope.
use orion_artifacts::Digest;
use orion_domain::Scope;
use orion_image::{MAX_ENVELOPE, verify};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags as F};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path},
    process::ExitCode,
};

// Refuse links and devices before opening. Pin each directory independently
// and check the final descriptor still names the original regular file.
fn read(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let name = path.file_name()?;
    let flags = F::RDONLY | F::CLOEXEC | F::NOFOLLOW | F::NONBLOCK;
    let mut dir = fs::open(".", flags | F::DIRECTORY, Mode::empty()).ok()?;
    for part in path.parent()?.components() {
        if part == Component::ParentDir {
            return None;
        }
        dir = fs::openat(&dir, part.as_os_str(), flags | F::DIRECTORY, Mode::empty()).ok()?;
    }
    let before = fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile || before.st_nlink != 1 {
        return None;
    }
    let file = File::from(fs::openat(&dir, name, flags | F::NOCTTY, Mode::empty()).ok()?);
    let opened = fs::fstat(&file).ok()?;
    let size = usize::try_from(opened.st_size).ok()?;
    if (before.st_dev, before.st_ino) != (opened.st_dev, opened.st_ino)
        || FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile
        || opened.st_nlink != 1
        || !(1..=limit).contains(&size)
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(size);
    file.take(size as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() == size).then_some(bytes)
}

fn inspect(
    org: &OsStr,
    project: &OsStr,
    revision: &OsStr,
    key: &Path,
    envelope: &Path,
) -> Option<Value> {
    let scope = Scope {
        org: org.to_str()?.parse().ok()?,
        project: project.to_str()?.parse().ok()?,
    };
    let expected = revision.to_str()?.parse::<Digest>().ok()?;
    let encoded = read(key, 64)?;
    if encoded.iter().any(u8::is_ascii_uppercase) {
        return None;
    }
    let mut public = [0; 32];
    hex::decode_to_slice(&encoded, &mut public).ok()?;
    let bytes = read(envelope, MAX_ENVELOPE)?;
    let verified = verify(&bytes, &public, scope).ok()?;
    if verified.revision() != expected {
        return None;
    }
    let manifest = verified.manifest();
    Some(json!({
        "verified": "template_metadata",
        "version": manifest.version,
        "name": verified.name(),
        "sequence": verified.sequence(),
        "revision": verified.revision(),
        "backend": manifest.profile.backend,
        "architecture": manifest.profile.architecture,
        "channel": manifest.profile.channel,
        "component_digest": verified.image(),
        "snapshot_digest": verified.snapshot(),
        "evidence": manifest.evidence,
    }))
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).take(6).collect();
    let [org, project, revision, key, envelope] = args.as_slice() else {
        eprintln!("Usage\n  image-inspector ORG PROJECT REVISION PUBLIC.hex TEMPLATE.json");
        return ExitCode::from(2);
    };
    let Some(summary) = inspect(org, project, revision, Path::new(key), Path::new(envelope)) else {
        eprintln!("Template metadata verification failed");
        return ExitCode::FAILURE;
    };
    if writeln!(io::stdout().lock(), "{summary}").is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
