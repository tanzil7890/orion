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
            let _ = mount.write("file", "inside", end());
        }
    });
    assert_eq!(std::fs::read(external.path()).unwrap(), b"outside");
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
