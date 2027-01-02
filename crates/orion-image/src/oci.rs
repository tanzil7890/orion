//! Inspect a staged OCI Image Layout inside the development builder. No
//! network, extraction, execution, or transfer of runtime configuration.
#[path = "registry.rs"]
mod registry;
#[path = "unpack.rs"]
mod unpack;
#[path = "validate.rs"]
mod validate;

use orion_artifacts::{Digest, MAX_MANIFEST};
use orion_errors::{Code, Result};
use registry::Registry;
use serde::{Deserialize, Serialize};
use std::path::Path;
use validate::{Config, Index, Manifest};

const LAYER_LIMIT: u64 = 16 * 1024 * 1024;
const IMAGE_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inspected {
    pub manifest: Digest,
    pub config: Digest,
    pub architecture: String,
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layer {
    pub digest: Digest,
    pub diff_id: Digest,
    pub compression: Compression,
    pub size: u64,
    pub expanded_size: u64,
    pub entries: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Compression {
    None,
    Gzip,
}

fn parse<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T> {
    // A descriptor document must be an object. Serde otherwise also
    // accepts positional arrays for named structs.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(Code::InvalidArgument);
    }
    serde_json::from_slice(bytes).map_err(|_| Code::InvalidArgument)
}

/// Resolve a tag once. A digest lookup reads the exact retained blob even
/// after the tag moves. The caller selects the trusted, immutable staging
/// directory. Keep the returned manifest digest for all subsequent uses.
pub fn inspect(layout: &Path, reference: &str, architecture: &str) -> Result<Inspected> {
    if !matches!(architecture, "amd64" | "arm64") {
        return Err(Code::IncompatibleTemplate);
    }
    let registry = Registry::open(layout)?;
    let index: Index = parse(&registry.index()?)?;
    let (digest, size) = index.resolve(reference, architecture)?;
    let raw = registry.blob(digest, size, MAX_MANIFEST)?;
    let manifest: Manifest = parse(&raw)?;
    manifest.check()?;
    let config = &manifest.config;
    let raw = registry.blob(config.digest, Some(config.size), MAX_MANIFEST)?;
    let config: Config = parse(&raw)?;
    let ids = config.diff_ids(architecture, manifest.layers.len())?;
    let mut tree = unpack::Tree::default();
    let mut layers = Vec::new();
    let mut remaining = IMAGE_LIMIT;
    for (desc, diff_id) in manifest.layers.iter().zip(ids) {
        let compression = desc.compression()?;
        let data = registry.blob(desc.digest, Some(desc.size), LAYER_LIMIT)?;
        let expanded = unpack::expand(&data, compression, remaining)?;
        if Digest::of(&expanded) != diff_id {
            return Err(Code::Forbidden);
        }
        let expanded_size = expanded.len() as u64;
        remaining -= expanded_size;
        layers.push(Layer {
            digest: desc.digest,
            diff_id,
            compression,
            size: desc.size,
            expanded_size,
            entries: tree.validate(&expanded)?,
        });
    }
    Ok(Inspected {
        manifest: digest,
        config: manifest.config.digest,
        architecture: architecture.into(),
        layers,
    })
}
