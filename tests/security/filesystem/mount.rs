use super::*;
use std::{os::unix::fs::symlink, time::Duration};
fn end() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
#[test]
fn boundaries_and_recovery() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut m = Mount::open(dir, true).unwrap();
    assert!(Mount::open(dir, false).is_err());
    for bad in ["../a", "/etc", "a/b", "a\\b", "..", ".pending", "a\0b"] {
        assert!(m.write(bad, "x", end()).is_err())
    }
    for i in 0..8 {
        m.write(&i.to_string(), &"a".repeat(2048), end()).unwrap()
    }
    assert_eq!(m.write("extra", "a", end()), Err(Code::ResourceExhausted));
    assert_eq!(m.read("1", 8, end()), Err(Code::ResourceExhausted));
    assert!(m.write("1", "bad", Instant::now()).is_err());
    m.write("1", "old", end()).unwrap();
    drop(m);
    std::fs::write(dir.join(".pending"), "uncommitted").unwrap();
    let mut m = Mount::open(dir, true).unwrap();
    assert_eq!(m.read("1", 8, end()).unwrap(), "old");
    for i in 8..32 {
        m.write(&i.to_string(), "", end()).unwrap()
    }
    assert_eq!(m.write("overflow", "", end()), Err(Code::ResourceExhausted));
    drop(m);
    assert_eq!(
        Mount::open(dir, false).unwrap().write("1", "a", end()),
        Err(Code::Forbidden)
    )
}
#[test]
fn concurrent_replacement_cannot_escape() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(external.path(), "outside").unwrap();
    let mut mount = Mount::open(root.path(), true).unwrap();
    let file = root.path().join("file");
    let tmp = root.path().join("swap");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..512 {
                symlink(external.path(), &tmp).unwrap();
                std::fs::rename(&tmp, &file).unwrap();
                std::fs::remove_file(&file).unwrap();
            }
        });
        for _ in 0..512 {
            assert_ne!(mount.read("file", 128, end()), Ok("outside".into()));
            if let Ok(bytes) = mount.checkpoint(end()) {
                assert!(!bytes.windows(7).any(|w| w == b"outside"));
            }
            let _ = mount.write("file", "inside", end());
        }
    });
    assert_eq!(std::fs::read(external.path()).unwrap(), b"outside");
}

#[test]
fn checkpoint_is_canonical_across_reopen_and_detects_changed_files() {
    let root = tempfile::tempdir().unwrap();
    let mut mount = Mount::open(root.path(), true).unwrap();
    assert_eq!(mount.checkpoint(end()).unwrap(), b"OFS\x01\x00");
    assert_eq!(
        mount.checkpoint(Instant::now()),
        Err(Code::DeadlineExceeded)
    );
    mount.write("z", "", end()).unwrap();
    mount.write("A.a", "é\0", end()).unwrap();
    let expected = b"OFS\x01\x02\x03A.a\x00\x03\xc3\xa9\x00\x01z\x00\x00";
    assert_eq!(mount.checkpoint(end()).unwrap(), expected);
    drop(mount);
    let reopened = Mount::open(root.path(), false).unwrap();
    assert_eq!(reopened.checkpoint(end()).unwrap(), expected);
    let path = root.path().join("A.a");
    std::fs::write(&path, "abc").unwrap();
    assert_ne!(reopened.checkpoint(end()).unwrap(), expected);
    std::fs::write(&path, "é\0").unwrap();
    std::fs::rename(path, root.path().join("A.b")).unwrap();
    assert_ne!(reopened.checkpoint(end()).unwrap(), expected);
}

#[test]
fn checkpoint_rechecks_all_limits_on_disk() {
    let root = tempfile::tempdir().unwrap();
    let path = |i: usize| root.path().join(format!("{i:096}"));
    for i in 0..32 {
        let size = if i < 8 { 2048 } else { 0 };
        std::fs::write(path(i), vec![b'a'; size]).unwrap();
    }
    let mount = Mount::open(root.path(), false).unwrap();
    assert_eq!(mount.checkpoint(end()).unwrap().len(), 19_557);
    std::fs::write(path(32), "").unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::ResourceExhausted));
    std::fs::remove_file(path(32)).unwrap();
    std::fs::write(path(8), "x").unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::ResourceExhausted));
    std::fs::write(path(0), [b'x'; 2049]).unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::PayloadTooLarge));
}

#[test]
fn checkpoint_refuses_unrepresentable_or_reserved_entries() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let root = tempfile::tempdir().unwrap();
    let mount = Mount::open(root.path(), false).unwrap();
    for invalid in [
        OsStr::new(".pending"),
        OsStr::new(".hidden"),
        OsStr::new("a\\b"),
        OsStr::new(&"x".repeat(97)),
        OsStr::new("café"),
        OsStr::from_bytes(b"\xff"),
    ] {
        let path = root.path().join(invalid);
        std::fs::write(&path, "data").unwrap();
        assert_eq!(mount.checkpoint(end()), Err(Code::InvalidArgument));
        std::fs::remove_file(path).unwrap();
    }
    std::fs::write(root.path().join("data"), [0xff]).unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::IncompatibleTemplate));
}

#[test]
fn checkpoint_uses_the_locked_directory_and_rejects_links_and_subdirectories() {
    let parent = tempfile::tempdir().unwrap();
    let original = parent.path().join("files");
    let moved = parent.path().join("moved");
    std::fs::create_dir(&original).unwrap();
    let mount = Mount::open(&original, false).unwrap();
    std::fs::rename(&original, &moved).unwrap();
    std::fs::create_dir(&original).unwrap();
    let outside = original.join("external");
    std::fs::write(&outside, "private").unwrap();
    assert_eq!(mount.checkpoint(end()).unwrap(), b"OFS\x01\x00");
    let leaf = moved.join("entry");
    symlink(&outside, &leaf).unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::Forbidden));
    std::fs::remove_file(&leaf).unwrap();
    std::fs::hard_link(&outside, &leaf).unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::Forbidden));
    std::fs::remove_file(&leaf).unwrap();
    std::fs::create_dir(leaf).unwrap();
    assert_eq!(mount.checkpoint(end()), Err(Code::Forbidden));
}
#[test]
fn restricted_service_uses_one_component_and_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = File::open(root.path()).unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    symlink(outside.path(), root.path().join("link")).unwrap();
    std::fs::write(root.path().join("plain"), "test").unwrap();
    for path in [
        "../plain",
        "link",
        "/absolute",
        "a/b",
        "café",
        "",
        &"a".repeat(97),
    ] {
        assert!(flat_open(&dir, path).is_err());
    }
    assert_eq!(
        flat_open(&dir, "plain").unwrap().metadata().unwrap().len(),
        4
    );
    std::fs::hard_link(outside.path(), root.path().join("linked")).unwrap();
    assert_eq!(
        Mount::open(root.path(), false)
            .unwrap()
            .read("linked", 12, end()),
        Err(Code::Forbidden)
    );
}
