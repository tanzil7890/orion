//! Transport only the known OCI files. No archive extraction or arbitrary file names.
use engine::sandbox::snapshot::{OciTag, Snapshot};
use orion_errors::{Code, Result};
use orion_protocol::flash::MAX_IMAGE;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
const DIR: &str = "/tmp/orion-oci";
#[track_caller]
fn invalid<T>(_: T) -> Code {
    eprintln!(
        "checkpoint validation failed at {}",
        std::panic::Location::caller().line()
    );
    Code::IncompatibleTemplate
}
fn stage<T>(run: impl FnOnce(&Path, OciTag) -> Result<T>) -> Result<T> {
    let root = Path::new(DIR);
    fs::create_dir(root).map_err(|e| {
        eprintln!("staging directory {:?}", e.kind());
        invalid(e)
    })?;
    let result = run(root, OciTag::new("orion").map_err(invalid)?);
    // A loaded snapshot retains its own mappings. Never rewrite a mapped inode.
    fs::remove_dir_all(root).map_err(invalid)?;
    result
}
fn valid(name: &str) -> bool {
    matches!(name, "oci-layout" | "index.json")
        || name
            .strip_prefix("blobs/sha256/")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn pack(snapshot: &Snapshot) -> Result<Vec<u8>> {
    stage(|root, tag| {
        snapshot.checked_save(root, &tag).map_err(|e| {
            if std::env::args().len() == 1 {
                eprintln!("synthetic checkpoint save {e}")
            }
            invalid(e)
        })?;
        let mut names = vec!["oci-layout".to_owned(), "index.json".to_owned()];
        for file in fs::read_dir(root.join("blobs/sha256")).map_err(invalid)? {
            let leaf = file
                .map_err(invalid)?
                .file_name()
                .into_string()
                .map_err(invalid)?;
            let name = format!("blobs/sha256/{leaf}");
            if !valid(&name) || names.len() >= 128 {
                return Err(Code::IncompatibleTemplate);
            }
            names.push(name)
        }
        let mut buf = Vec::new();
        for name in names {
            let mut f = fs::File::open(root.join(&name)).map_err(invalid)?;
            let size = f.metadata().map_err(invalid)?.len() as usize;
            if size > MAX_IMAGE || buf.len() + size + name.len() + 5 > MAX_IMAGE {
                return Err(Code::ResourceExhausted);
            }
            buf.push(name.len() as u8);
            buf.extend_from_slice(name.as_bytes());
            buf.extend_from_slice(&(size as u32).to_be_bytes());
            let start = buf.len();
            buf.resize(start + size, 0);
            f.read_exact(&mut buf[start..]).map_err(invalid)?;
        }
        Ok(buf)
    })
}
pub fn unpack(mut buf: &[u8]) -> Result<Snapshot> {
    if buf.len() > MAX_IMAGE {
        return Err(Code::ResourceExhausted);
    }
    stage(|root, tag| {
        fs::create_dir_all(root.join("blobs/sha256")).map_err(invalid)?;
        let mut count = 0;
        while !buf.is_empty() {
            count += 1;
            let n = buf[0] as usize;
            if buf.len() < n + 5 || count > 128 {
                return Err(Code::IncompatibleTemplate);
            }
            let name = std::str::from_utf8(&buf[1..=n]).map_err(invalid)?;
            let size = u32::from_be_bytes(buf[n + 1..n + 5].try_into().map_err(invalid)?) as usize;
            if !valid(name) || size > buf.len() - n - 5 {
                return Err(Code::IncompatibleTemplate);
            }
            fs::File::create_new(root.join(name))
                .and_then(|mut file| file.write_all(&buf[n + 5..n + 5 + size]))
                .map_err(invalid)?;
            buf = &buf[n + 5 + size..]
        }
        Snapshot::checked_load(root, tag).map_err(|e| {
            if std::env::args().len() == 1 {
                eprintln!("synthetic checkpoint load {e}")
            }
            invalid(e)
        })
    })
}
