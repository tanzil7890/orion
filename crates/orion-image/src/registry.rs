//! A read-only OCI layout with no external blob fallback. All lookups below
//! the trusted root use fixed components or a validated SHA-256 hex digest.
use super::parse;
use orion_artifacts::{Digest, MAX_MANIFEST};
use orion_errors::{Code, Result};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags as F};
use serde::Deserialize;
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

pub(super) struct Registry {
    layout: File,
    blobs: File,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Layout {
    image_layout_version: String,
}

fn access(_: rustix::io::Errno) -> Code {
    Code::Forbidden
}

fn io(_: std::io::Error) -> Code {
    Code::Unavailable
}

fn flags() -> F {
    F::RDONLY | F::NOFOLLOW | F::CLOEXEC | F::NONBLOCK
}

fn directory(parent: &File, name: &str) -> Result<File> {
    let child = File::from(
        fs::openat(parent, name, flags() | F::DIRECTORY, Mode::empty()).map_err(access)?,
    );
    if child.metadata().map_err(io)?.dev() != parent.metadata().map_err(io)?.dev() {
        return Err(Code::Forbidden);
    }
    Ok(child)
}

fn read(dir: &File, name: &str, size: Option<u64>, max: u64) -> Result<Vec<u8>> {
    // Refuse special files before open. Compare the opened handle too.
    let stat = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(access)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(Code::Forbidden);
    }
    let file = File::from(fs::openat(dir, name, flags(), Mode::empty()).map_err(access)?);
    let meta = file.metadata().map_err(io)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.dev() != dir.metadata().map_err(io)?.dev()
        || meta.ino() != stat.st_ino
        || size.is_some_and(|n| n != meta.len())
    {
        return Err(Code::Forbidden);
    }
    if meta.len() == 0 || meta.len() > max {
        return Err(Code::PayloadTooLarge);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(meta.len() + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 != meta.len() {
        return Err(Code::Forbidden);
    }
    Ok(bytes)
}

impl Registry {
    pub(super) fn open(root: &Path) -> Result<Self> {
        let layout =
            File::from(fs::open(root, flags() | F::DIRECTORY, Mode::empty()).map_err(access)?);
        let version: Layout = parse(&read(&layout, "oci-layout", None, MAX_MANIFEST)?)?;
        if version.image_layout_version != "1.0.0" {
            return Err(Code::IncompatibleTemplate);
        }
        let blobs = directory(&directory(&layout, "blobs")?, "sha256")?;
        Ok(Self { layout, blobs })
    }

    pub(super) fn index(&self) -> Result<Vec<u8>> {
        read(&self.layout, "index.json", None, MAX_MANIFEST)
    }

    pub(super) fn blob(&self, digest: Digest, size: Option<u64>, max: u64) -> Result<Vec<u8>> {
        let name = digest.to_string();
        let bytes = read(
            &self.blobs,
            name.strip_prefix("sha256:").ok_or(Code::InvalidArgument)?,
            size,
            max,
        )?;
        if Digest::of(&bytes) != digest {
            return Err(Code::Forbidden);
        }
        Ok(bytes)
    }
}
