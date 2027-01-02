use orion_errors::{Code, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use std::{fmt, str::FromStr};

const CHUNK_OVERHEAD: u64 = 12 + 16;
pub const MAX_BLOB: u64 = 64 * 1024 * 1024;
pub const MAX_MANIFEST: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Digest([u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", hex::encode(self.0))
    }
}

impl FromStr for Digest {
    type Err = Code;
    fn from_str(s: &str) -> Result<Self> {
        let text = s.strip_prefix("sha256:").ok_or(Code::InvalidArgument)?;
        if text.len() != 64 || text.bytes().any(|c| c.is_ascii_uppercase()) {
            return Err(Code::InvalidArgument);
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(text, &mut bytes).map_err(|_| Code::InvalidArgument)?;
        Ok(Self(bytes))
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(de)?
            .parse()
            .map_err(|_| serde::de::Error::custom("invalid artifact digest"))
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    Memory,
    Filesystem,
    Manifest,
    Component,
    WarmTemplate,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Compression {
    None,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Encryption {
    None,
    Aes256Gcm,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    digest: Digest,
    size: u64,
    media_type: MediaType,
    compression: Compression,
    encryption: Encryption,
}

/// Describes the exact stored bytes. Checkpoint chunks include a 12-byte
/// nonce and a 16-byte authentication tag. The store treats them as opaque.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Fields")]
pub struct Descriptor(Fields);

impl Descriptor {
    pub fn new(digest: Digest, size: u64, media_type: MediaType) -> Result<Self> {
        let encryption = match media_type {
            MediaType::Manifest if (1..=MAX_MANIFEST).contains(&size) => Encryption::None,
            MediaType::Component | MediaType::WarmTemplate if (1..=MAX_BLOB).contains(&size) => {
                Encryption::None
            }
            MediaType::Memory | MediaType::Filesystem
                if size > CHUNK_OVERHEAD && size <= MAX_BLOB =>
            {
                Encryption::Aes256Gcm
            }
            _ => return Err(Code::InvalidArgument),
        };
        Ok(Self(Fields {
            digest,
            size,
            media_type,
            compression: Compression::None,
            encryption,
        }))
    }
    pub fn of(data: &[u8], media_type: MediaType) -> Result<Self> {
        Self::new(Digest::of(data), data.len() as u64, media_type)
    }
    pub fn digest(self) -> Digest {
        self.0.digest
    }
    pub fn size(self) -> u64 {
        self.0.size
    }
    /// Declared bytes after removing framing, without decrypting content.
    pub fn payload_size(self) -> u64 {
        match self.0.encryption {
            Encryption::None => self.size(),
            Encryption::Aes256Gcm => self.size() - CHUNK_OVERHEAD,
        }
    }
    pub fn media_type(self) -> MediaType {
        self.0.media_type
    }
}

impl TryFrom<Fields> for Descriptor {
    type Error = &'static str;
    fn try_from(fields: Fields) -> std::result::Result<Self, Self::Error> {
        Self::new(fields.digest, fields.size, fields.media_type)
            .ok()
            .filter(|d| d.0 == fields)
            .ok_or("invalid artifact descriptor")
    }
}
