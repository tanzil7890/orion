//! Validate USTAR records in memory. Never pass a name to the filesystem.
//! Raw records keep extension metadata visible so a parser cannot silently
//! rewrite a name, insert a sparse extent or skip a link before inspection.
use super::Compression;
use flate2::bufread::GzDecoder;
use orion_errors::{Code, Result};
use std::{borrow::Cow, collections::BTreeMap, io::Read};
use tar::Header;

const MAX_EXPANDED: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: u32 = 4096;
const BLOCK: usize = 512;

pub(super) fn expand(bytes: &[u8], kind: Compression, remaining: u64) -> Result<Cow<'_, [u8]>> {
    let limit = remaining.min(MAX_EXPANDED);
    match kind {
        Compression::None if bytes.len() as u64 <= limit => Ok(Cow::Borrowed(bytes)),
        Compression::None => Err(Code::PayloadTooLarge),
        Compression::Gzip => {
            // One stream, no optional names, comments or other header extensions.
            if !bytes.starts_with(&[0x1f, 0x8b, 8, 0]) {
                return Err(Code::InvalidArgument);
            }
            // Account for the usual zero padding on tiny tar archives.
            let limit = limit.min(bytes.len() as u64 * 128 + 10 * 1024);
            let mut decoded = Vec::new();
            let mut decoder = GzDecoder::new(bytes);
            decoder
                .by_ref()
                .take(limit + 1)
                .read_to_end(&mut decoded)
                .map_err(|_| Code::InvalidArgument)?;
            if decoded.len() as u64 > limit {
                return Err(Code::PayloadTooLarge);
            }
            if !decoder.into_inner().is_empty() {
                return Err(Code::InvalidArgument);
            }
            Ok(Cow::Owned(decoded))
        }
    }
}

#[derive(Default)]
pub(super) struct Tree {
    paths: BTreeMap<String, (u32, bool)>,
    count: u32,
    layer: u32,
}

fn zeros(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

fn padded(field: &[u8]) -> bool {
    field
        .iter()
        .position(|&b| b == 0)
        .is_none_or(|i| zeros(&field[i..]))
}

// Accept octal fields with ordinary tar padding, never base-256, signs or
// numeric suffixes hidden after the first NUL byte.
fn octal(field: &[u8]) -> bool {
    let mut digits = field.iter().copied().skip_while(|&b| b == b' ');
    if !matches!(digits.next(), Some(b'0'..=b'7')) {
        return false;
    }
    digits
        .skip_while(|b| matches!(b, b'0'..=b'7'))
        .all(|b| matches!(b, 0 | b' '))
}

fn record(block: &[u8]) -> Result<(String, bool, usize)> {
    let mut header = Header::new_ustar();
    header.as_mut_bytes().copy_from_slice(block);
    let raw = header.as_ustar().ok_or(Code::InvalidArgument)?;
    if !padded(&raw.name)
        || raw.name[0] == 0
        || !padded(&raw.prefix)
        || !zeros(&raw.linkname)
        || !zeros(&raw.pad)
        || !octal(&raw.cksum)
        || !octal(&raw.mode)
        || !octal(&raw.size)
        || !octal(&raw.mtime)
        || (!zeros(&raw.uid) && !octal(&raw.uid))
        || (!zeros(&raw.gid) && !octal(&raw.gid))
    {
        return Err(Code::InvalidArgument);
    }
    let directory = match raw.typeflag[0] {
        0 | b'0' => false,
        b'5' => true,
        _ => return Err(Code::Forbidden),
    };
    let checksum = header.cksum().map_err(|_| Code::InvalidArgument)?;
    header.set_cksum();
    if header.cksum().ok() != Some(checksum) {
        return Err(Code::InvalidArgument);
    }
    let size = header.entry_size().map_err(|_| Code::InvalidArgument)?;
    if (directory && size != 0)
        || size > MAX_EXPANDED
        || header.mode().map_err(|_| Code::InvalidArgument)? & !0o777 != 0
    {
        return Err(Code::Forbidden);
    }
    let bytes = header.path_bytes();
    let path = std::str::from_utf8(&bytes).map_err(|_| Code::InvalidArgument)?;
    let path = if directory {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    if path.len() > 255
        || path.split('/').count() > 32
        || path.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || part.starts_with(".wh.")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        })
    {
        return Err(Code::Forbidden);
    }
    Ok((path.to_owned(), directory, size as usize))
}

impl Tree {
    fn insert(&mut self, name: String, directory: bool) -> Result<()> {
        if self
            .paths
            .get(&name)
            .is_some_and(|&(layer, dir)| layer == self.layer || directory != dir)
        {
            return Err(Code::Conflict);
        }
        for (i, _) in name.match_indices('/') {
            if let Some((_, false)) = self.paths.get(&name[..i]) {
                return Err(Code::Conflict);
            }
        }
        if !directory {
            let prefix = format!("{name}/");
            if self
                .paths
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(key, _)| key.starts_with(&prefix))
            {
                return Err(Code::Conflict);
            }
        }
        self.paths.insert(name, (self.layer, directory));
        Ok(())
    }

    pub(super) fn validate(&mut self, mut bytes: &[u8]) -> Result<u32> {
        if !bytes.len().is_multiple_of(BLOCK) {
            return Err(Code::InvalidArgument);
        }
        self.layer += 1;
        let before = self.count;
        while bytes.len() >= BLOCK * 2 {
            let (block, rest) = bytes.split_at(BLOCK);
            if zeros(block) {
                if !zeros(rest) {
                    return Err(Code::InvalidArgument);
                }
                return Ok(self.count - before);
            }
            if self.count == MAX_ENTRIES {
                return Err(Code::ResourceExhausted);
            }
            let (name, directory, size) = record(block)?;
            self.insert(name, directory)?;
            self.count += 1;
            let end = size.next_multiple_of(BLOCK);
            if end > rest.len() || !zeros(&rest[size..end]) {
                return Err(Code::InvalidArgument);
            }
            bytes = &rest[end..];
        }
        Err(Code::InvalidArgument)
    }
}
