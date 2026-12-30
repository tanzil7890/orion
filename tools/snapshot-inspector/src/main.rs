//! Offline metadata inspection only. Never open chunks or release keys.
use orion_artifacts::{Descriptor, MAX_MANIFEST, MediaType};
use orion_snapshot::{Capture, VerifiedManifest};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags as F};
use serde::Deserialize;
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expectation {
    capture: Capture,
    descriptor: Descriptor,
    public_key: String,
}

// Pin each directory before resolving the next component. Refuse special
// files before opening, then recheck the opened file and bound the read.
fn read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let name = path.file_name()?;
    let flags = F::RDONLY | F::CLOEXEC | F::NOFOLLOW | F::NONBLOCK;
    let dir_flags = flags | F::DIRECTORY;
    let mut directory = fs::open(".", dir_flags, Mode::empty()).ok()?;
    for part in path.parent()?.components() {
        directory = fs::openat(&directory, part.as_os_str(), dir_flags, Mode::empty()).ok()?;
    }
    let stat = fs::statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return None;
    }
    let file = File::from(fs::openat(&directory, name, flags | F::NOCTTY, Mode::empty()).ok()?);
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !(1..=limit).contains(&meta.len()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(meta.len() + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == meta.len()).then_some(bytes)
}

fn inspect(expectation: &Path, envelope: &Path) -> Result<(), &'static str> {
    let trusted = read(expectation, MAX_MANIFEST).ok_or("Cannot read expectation")?;
    let expected: Expectation =
        serde_json::from_slice(&trusted).map_err(|_| "Invalid expectation")?;
    let mut key = [0; 32];
    hex::decode_to_slice(&expected.public_key, &mut key).map_err(|_| "Invalid public key")?;
    if expected.descriptor.media_type() != MediaType::Manifest {
        return Err("Expected a manifest descriptor");
    }
    let bytes = read(envelope, expected.descriptor.size()).ok_or("Cannot read envelope")?;
    let verified = VerifiedManifest::verify(&bytes, &key, &expected.capture)
        .map_err(|_| "Manifest verification failed")?;
    if verified.descriptor() != expected.descriptor {
        return Err("Manifest descriptor mismatch");
    }

    let manifest = verified.manifest();
    let summary = serde_json::json!({
        "snapshot_format_version": manifest.profile.snapshot_format_version,
        "runtime_backend": manifest.profile.runtime_backend,
        "runtime_backend_version": manifest.profile.runtime_backend_version,
        "memory_chunks": manifest.memory_artifacts.len(),
        "filesystem_chunks": manifest.filesystem_artifacts.len(),
        "declared_bytes": verified.descriptors().map(|d| d.size()).sum::<u64>(),
        "manifest_digest": verified.descriptor().digest(),
    });
    writeln!(io::stdout().lock(), "{summary}").map_err(|_| "Cannot write summary")
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(expected), Some(envelope), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("Usage\n  snapshot-inspector EXPECTATION.json ENVELOPE.json");
        return ExitCode::from(2);
    };
    match inspect(Path::new(&expected), Path::new(&envelope)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
