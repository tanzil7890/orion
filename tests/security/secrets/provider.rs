use super::*;
use std::time::Duration;
#[test]
fn exposure_barrier_survives_revoke_and_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path();
    let mut p = Provider::development(
        b"fixture-only".to_vec(),
        Instant::now() + Duration::from_secs(3),
    );
    assert!(p.sign("other", "test").is_err());
    assert_eq!(p.sign("dev/sign", "test").unwrap().len(), 32);
    allow_copy(path).unwrap();
    p.expose("dev/sign", path, |v| {
        assert!(allow_copy(path).is_err());
        assert_eq!(v, b"fixture-only")
    })
    .unwrap();
    p.revoke();
    assert_eq!(p.sign("dev/sign", "test"), Err(Code::Forbidden));
    drop(p);
    assert!(allow_copy(path).is_err());
    assert_eq!(
        std::fs::read_to_string(path.join("taint")).unwrap(),
        "SecretExposed\nSnapshotBlocked\n"
    );
    assert!(
        Provider::development(vec![0; 32], Instant::now())
            .sign("dev/sign", "a")
            .is_err()
    );
}
#[test]
fn failed_barrier_never_delivers() {
    let d = tempfile::tempdir().unwrap();
    let p = Provider::development(vec![1], Instant::now() + Duration::from_secs(2));
    assert!(
        p.expose("dev/sign", &d.path().join("missing"), |_| panic!(
            "delivery"
        ))
        .is_err()
    );
}
