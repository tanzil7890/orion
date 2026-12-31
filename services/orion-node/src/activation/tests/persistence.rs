use super::*;
use std::os::unix::fs::symlink;

#[test]
fn lock_and_invalid_journal_entries_fail_closed() -> Result<()> {
    let mut f = Fixture::new()?;
    assert!(matches!(
        Journal::open(
            f.root.path(),
            &f.agent.node,
            f.control.public(),
            f.agent.key.public()
        ),
        Err(Code::Conflict)
    ));
    f.send(Action::Start)?;
    let path = fs::read_dir(f.root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&path, b"broken").unwrap();
    assert_eq!(f.restart().err(), Some(Code::InvalidArgument));
    let f = Fixture::new()?;
    symlink("absent", f.root.path().join("tampered")).unwrap();
    assert!(f.restart().is_err());
    let f = Fixture::new()?;
    fs::set_permissions(f.root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(f.restart().err(), Some(Code::Forbidden));
    Ok(())
}

#[test]
fn failed_write_prevents_activation_and_poisons_agent() -> Result<()> {
    let mut f = Fixture::new()?;
    symlink("absent", f.root.path().join(".activation.pending")).unwrap();
    assert_eq!(f.send(Action::Start), Err(Code::Unavailable));
    assert_eq!(f.send(Action::Start), Err(Code::OutcomeUnknown));
    assert_eq!(f.agent.runner.starts, 0);
    Ok(())
}

#[test]
fn valid_but_mismatched_receipts_are_quarantined() -> Result<()> {
    let mut f = Fixture::new()?;
    f.send(Action::Start)?;
    let path = fs::read_dir(f.root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let read = || serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap();
    let old = read();
    f.send(Action::Inspect)?;
    let mut latest = read();
    latest["receipt"] = old["receipt"].clone();
    fs::write(&path, serde_json::to_vec(&latest).unwrap()).unwrap();
    assert_eq!(f.restart().err(), Some(Code::Forbidden));
    Ok(())
}
