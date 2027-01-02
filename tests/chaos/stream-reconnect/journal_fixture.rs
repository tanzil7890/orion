use super::*;
use tempfile::TempDir;

pub(super) const KEY: [u8; 32] = [9; 32];
pub(super) const STATE: &str = "replay.v1";

pub(super) fn directory() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), Permissions::from_mode(0o700)).unwrap();
    root
}

pub(super) fn execute(s: &Sessions, f: &Frame) -> Batch {
    s.handle(
        OWNER,
        f.clone(),
        3000,
        |_, _, _, _| Ok(success("private response split in two")),
        |_| panic!(),
    )
    .unwrap()
}
