//! A narrow Linux image subset. Unsupported descriptor extensions such as
//! external URLs and inline payloads cannot supply alternative bytes.
use super::Compression;
use orion_artifacts::Digest;
use orion_errors::{Code, Result};
use serde::{Deserialize, de::IgnoredAny};

const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Platform {
    architecture: String,
    os: String,
    variant: Option<String>,
}

fn platform(os: &str, arch: &str, variant: Option<&str>, expected: &str) -> Result<()> {
    if os == "linux"
        && arch == expected
        && matches!(
            (arch, variant),
            ("amd64", None | Some("v1")) | ("arm64", None | Some("v8"))
        )
    {
        Ok(())
    } else {
        Err(Code::IncompatibleTemplate)
    }
}

#[derive(Deserialize)]
struct Annotations {
    #[serde(rename = "org.opencontainers.image.ref.name")]
    reference: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Descriptor {
    media_type: String,
    pub digest: Digest,
    pub size: u64,
    platform: Option<Platform>,
    annotations: Option<Annotations>,
}

impl Descriptor {
    pub fn compression(&self) -> Result<Compression> {
        match self.media_type.as_str() {
            "application/vnd.oci.image.layer.v1.tar" => Ok(Compression::None),
            "application/vnd.oci.image.layer.v1.tar+gzip" => Ok(Compression::Gzip),
            _ => Err(Code::UnsupportedMediaType),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Index {
    media_type: Option<String>,
    schema_version: u32,
    manifests: Vec<Descriptor>,
    #[serde(rename = "annotations")]
    _annotations: Option<IgnoredAny>,
}

fn repository(name: &str) -> bool {
    // An optional registry port is a literal part of the offline label.
    // No part of a reference ever becomes a hostname or filesystem path.
    let has_host = name.contains('/');

    !name.is_empty()
        && name.len() <= 255
        && name.split('/').enumerate().all(|(index, part)| {
            let part = match part.split_once(':') {
                Some((host, port))
                    if index == 0
                        && has_host
                        && port
                            .parse::<u16>()
                            .is_ok_and(|n| n > 0 && n.to_string() == port) =>
                {
                    host
                }
                Some(_) => return false,
                None => part,
            };
            let bytes = part.as_bytes();
            bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(b))
        })
}

fn tag(name: &str) -> bool {
    let name = match name.rsplit_once(':') {
        Some((repo, tag)) if repository(repo) => tag,
        Some(_) => return false,
        None => name,
    };
    (1..=128).contains(&name.len())
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Index {
    pub fn resolve(self, reference: &str, expected: &str) -> Result<(Digest, Option<u64>)> {
        if self.schema_version != 2 || self.media_type.is_some_and(|v| v != INDEX) {
            return Err(Code::IncompatibleTemplate);
        }
        if let Some((repo, digest)) = reference.split_once('@') {
            if !repository(repo) {
                return Err(Code::InvalidArgument);
            }
            return Ok((digest.parse()?, None));
        }
        if reference.starts_with("sha256:") {
            return Ok((reference.parse()?, None));
        }
        if !tag(reference) {
            return Err(Code::InvalidArgument);
        }
        let mut matches = self.manifests.into_iter().filter(|d| {
            d.annotations.as_ref().and_then(|a| a.reference.as_deref()) == Some(reference)
        });
        let selected = matches.next().ok_or(Code::NotFound)?;
        if matches.next().is_some() {
            return Err(Code::Conflict);
        }
        if selected.media_type != MANIFEST {
            return Err(Code::UnsupportedMediaType);
        }
        if let Some(p) = selected.platform {
            platform(&p.os, &p.architecture, p.variant.as_deref(), expected)?;
        }
        Ok((selected.digest, Some(selected.size)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    media_type: Option<String>,
    schema_version: u32,
    pub config: Descriptor,
    pub layers: Vec<Descriptor>,
    #[serde(rename = "annotations")]
    _annotations: Option<IgnoredAny>,
}

impl Manifest {
    pub fn check(&self) -> Result<()> {
        if self.schema_version != 2
            || self.media_type.as_ref().is_some_and(|v| v != MANIFEST)
            || self.config.media_type != CONFIG
            || self.config.platform.is_some()
            || self.layers.iter().any(|layer| layer.platform.is_some())
        {
            return Err(Code::IncompatibleTemplate);
        }
        if !(1..=16).contains(&self.layers.len()) {
            return Err(Code::InvalidArgument);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    r#type: String,
    diff_ids: Vec<Digest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    architecture: String,
    os: String,
    variant: Option<String>,
    rootfs: Root,
    // Commands and environment are inert. None of this metadata is forwarded
    // to a host process, copied into the result or used as evidence.
    #[serde(rename = "config")]
    _config: Option<IgnoredAny>,
    #[serde(rename = "history")]
    _history: Option<IgnoredAny>,
    #[serde(rename = "author")]
    _author: Option<String>,
    #[serde(rename = "created")]
    _created: Option<String>,
}

impl Config {
    pub fn diff_ids(self, expected: &str, count: usize) -> Result<Vec<Digest>> {
        platform(
            &self.os,
            &self.architecture,
            self.variant.as_deref(),
            expected,
        )?;
        if self.rootfs.r#type != "layers" || self.rootfs.diff_ids.len() != count {
            return Err(Code::IncompatibleTemplate);
        }
        Ok(self.rootfs.diff_ids)
    }
}
