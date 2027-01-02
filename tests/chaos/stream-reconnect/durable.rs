//! File failure cuts against the actual encrypted replay journal.
//! These callbacks model a worker boundary. They never execute guest code.
use super::*;
use std::{
    fs::{self, Permissions},
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
mod journal_fixture;
use journal_fixture::*;

const STAGE: &str = ".replay.pending";

#[test]
fn interrupted_stdin_is_never_replayed_or_redispatched() {
    let temp = directory();
    let root = temp.path();
    let s = Sessions::initialize(root, KEY).unwrap();
    let f = start("echo", 256);
    no_work(&s, f.clone()).unwrap();
    let data = next(
        &f,
        2,
        1,
        Input::Stdin {
            data: "partial".into(),
            end: false,
        },
    );
    no_work(&s, data).unwrap();
    assert_eq!(s.reload(), Err(Code::Conflict));
    drop(s);
    let s = Sessions::recover(root, KEY).unwrap();
    let data = next(
        &f,
        3,
        1,
        Input::Stdin {
            data: "final".into(),
            end: true,
        },
    );
    assert_eq!(no_work(&s, data), Err(Code::OutcomeUnknown));
    assert_eq!(no_work(&s, f), Err(Code::OutcomeUnknown));
}

#[test]
fn expiry_charges_downtime_and_old_start_ids_cannot_revive() {
    let tmp = directory();
    let root = tmp.path();
    let s = Sessions::initialize(root, KEY).unwrap();
    let f = start("read", 256);
    execute(&s, &f);
    {
        let mut table = s.0.lock().unwrap();
        table.sessions.get_mut(&f.exec_id).unwrap().deadline =
            Instant::now() - Duration::from_secs(REPLAY_SECS) + Duration::from_millis(150);
        table.persist().unwrap();
    }
    drop(s);
    thread::sleep(Duration::from_millis(200));
    let s = Sessions::recover(root, KEY).unwrap();
    assert_eq!(
        no_work(&s, next(&f, 2, 0, Input::Resume { window: 256 })),
        Err(Code::NotFound)
    );
    assert_eq!(no_work(&s, f.clone()), Err(Code::PreconditionFailed));
    s.0.lock().unwrap().seen.insert(f.exec_id, Instant::now());
    s.sweep().unwrap();
    s.reload().unwrap();
    assert!(s.0.lock().unwrap().seen.is_empty());
    for raw in [
        "req_00000000-0000-7000-8000-000000000001",
        "req_ffffffff-ffff-7000-8000-000000000001",
    ] {
        let expired = Frame {
            exec_id: raw.parse().unwrap(),
            ..f.clone()
        };
        assert_eq!(no_work(&s, expired), Err(Code::PreconditionFailed));
    }
}

#[test]
fn incorrect_key_or_corrupted_state_never_resets_history() {
    let temp = directory();
    let dir = temp.path();
    assert!(Sessions::recover(dir, KEY).is_err());
    assert!(Sessions::initialize(dir, [0; 32]).is_err());
    let s = Sessions::initialize(dir, KEY).unwrap();
    let f = start("fail", 256);
    let original = execute(&s, &f);
    assert!(matches!(Sessions::recover(dir, KEY), Err(Code::Conflict)));
    drop(s);
    assert!(matches!(
        Sessions::initialize(dir, KEY),
        Err(Code::Conflict)
    ));
    assert!(matches!(
        Sessions::recover(dir, [4; 32]),
        Err(Code::Forbidden)
    ));
    let current = dir.join(STATE);
    let bytes = fs::read(&current).unwrap();
    let stage = dir.join(STAGE);
    fs::write(&stage, b"interrupted capture").unwrap();
    fs::set_permissions(&stage, Permissions::from_mode(0o600)).unwrap();
    let mut corrupt = bytes.clone();
    corrupt[12] ^= 1;
    fs::write(&current, &corrupt).unwrap();
    assert!(matches!(Sessions::recover(dir, KEY), Err(Code::Forbidden)));
    assert!(stage.is_file());
    fs::write(&current, &bytes).unwrap();
    let s = Sessions::recover(dir, KEY).unwrap();
    assert!(!stage.exists());
    assert_eq!(no_work(&s, f).unwrap(), original);
    drop(s);
    // Authenticated bytes belong to this exact directory, even under the same key.
    let other = directory();
    fs::copy(&current, other.path().join(STATE)).unwrap();
    assert!(matches!(
        Sessions::recover(other.path(), KEY),
        Err(Code::Forbidden)
    ));
    fs::OpenOptions::new()
        .write(true)
        .open(&current)
        .unwrap()
        .set_len(2 * 1024 * 1024 + 1)
        .unwrap();
    assert!(matches!(Sessions::recover(dir, KEY), Err(Code::Forbidden)));
}

#[test]
fn require_private_files_and_reject_path_substitution() {
    let parent = directory();
    let dir = parent.path().join("journal");
    fs::create_dir(&dir).unwrap();
    let mode = |path: &Path, n| fs::set_permissions(path, Permissions::from_mode(n)).unwrap();
    mode(&dir, 0o755);
    assert!(matches!(
        Sessions::initialize(&dir, KEY),
        Err(Code::Forbidden)
    ));
    mode(&dir, 0o700);
    let s = Sessions::initialize(&dir, KEY).unwrap();
    let file = dir.join(STATE);
    let extra = parent.path().join("extra");
    assert_eq!(
        file.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    fs::hard_link(&file, &extra).unwrap();
    assert!(no_work(&s, start("read", 0)).is_err());
    drop(s);
    assert!(Sessions::recover(&dir, KEY).is_err());
    fs::remove_file(&extra).unwrap();
    mode(&file, 0o644);
    assert!(Sessions::recover(&dir, KEY).is_err());
    mode(&file, 0o600);
    fs::rename(&file, &extra).unwrap();
    symlink(&extra, &file).unwrap();
    assert!(Sessions::recover(&dir, KEY).is_err());
    fs::remove_file(&file).unwrap();
    fs::rename(&extra, &file).unwrap();
    let s = Sessions::recover(&dir, KEY).unwrap();
    fs::rename(&dir, &extra).unwrap();
    symlink(&extra, &dir).unwrap();
    assert!(no_work(&s, start("read", 0)).is_err());
    drop(s);
    assert!(Sessions::recover(&dir, KEY).is_err());
}

#[test]
fn write_failure_after_effect_blocks_every_reply_until_recovery() {
    let tmp = directory();
    let root = tmp.path();
    let s = Sessions::initialize(root, KEY).unwrap();
    let f = start("increment", 256);
    let result = s.handle(
        OWNER,
        f.clone(),
        3000,
        |_, _, _, _| {
            // Force the exclusive staging create to fail after the effect.
            let mut file = fs::File::create(root.join(STAGE)).unwrap();
            file.set_permissions(Permissions::from_mode(0o600)).unwrap();
            file.write_all(b"occupied").unwrap();
            Ok(success("1"))
        },
        |_| panic!(),
    );
    assert_eq!(result, Err(Code::OutcomeUnknown));
    assert_eq!(no_work(&s, f.clone()), Err(Code::OutcomeUnknown));
    assert_eq!(no_work(&s, start("read", 0)), Err(Code::OutcomeUnknown));
    drop(s);
    let s = Sessions::recover(root, KEY).unwrap();
    assert_eq!(no_work(&s, f), Err(Code::OutcomeUnknown));
}

#[test]
fn maximum_live_table_and_tombstones_fit_the_disk_bound() {
    let tmp = directory();
    let s = Sessions::initialize(tmp.path(), KEY).unwrap();
    {
        let mut table = s.0.lock().unwrap();
        let now = Instant::now();
        for _ in 0..MAX_SESSIONS {
            let frame = start("read", 256);
            let item = table.open(OWNER, &frame, now, 3000).unwrap();
            item.receive(frame, now, 3000).unwrap();
            item.finish(Ok(success(&"\0".repeat(MAX_OUTPUT))), now);
        }
        for _ in MAX_SESSIONS..MAX_HISTORY {
            table.seen.insert(
                RequestId::generate(),
                now + Duration::from_secs(HISTORY_SECS),
            );
        }
        table.persist().unwrap();
    }
    s.reload().unwrap();
    assert_eq!(s.0.lock().unwrap().sessions.len(), MAX_SESSIONS);
    assert_eq!(s.0.lock().unwrap().seen.len(), MAX_HISTORY);
    assert_eq!(no_work(&s, start("read", 0)), Err(Code::ResourceExhausted));
    assert!(tmp.path().join(STATE).metadata().unwrap().len() <= 2 * 1024 * 1024);
}

#[test]
fn reload_waits_for_dispatch_even_after_cancellation_and_pruning() {
    let tmp = directory();
    let s = Sessions::initialize(tmp.path(), KEY).unwrap();
    let f = start("increment", 256);
    let (began, active) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            s.handle(
                OWNER,
                f.clone(),
                3000,
                move |_, _, _, _| {
                    began.send(()).unwrap();
                    blocked.recv_timeout(Duration::from_secs(3)).unwrap();
                    Ok(success("1"))
                },
                |_| panic!(),
            )
        });
        active.recv_timeout(Duration::from_secs(3)).unwrap();
        let cancel = next(&f, 2, 0, Input::Cancel {});
        let batch = s
            .handle(OWNER, cancel, 3000, |_, _, _, _| panic!(), |_| Ok(()))
            .unwrap();
        assert_eq!(exit(&batch), Reason::Error(Code::Cancelled));
        assert_eq!(s.reload(), Err(Code::Conflict));

        s.0.lock()
            .unwrap()
            .sessions
            .get_mut(&f.exec_id)
            .unwrap()
            .deadline = Instant::now() - Duration::from_secs(REPLAY_SECS);
        s.sweep().unwrap();
        assert!(s.0.lock().unwrap().sessions.is_empty());
        assert_eq!(s.reload(), Err(Code::Conflict));
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Err(Code::OutcomeUnknown));
    });
    s.reload().unwrap();
}

#[test]
fn cancellation_receipt_and_ack_survive_multiple_reopens() {
    let tmp = directory();
    let root = tmp.path();
    let s = Sessions::initialize(root, KEY).unwrap();
    let f = start("echo", 256);
    no_work(&s, f.clone()).unwrap();
    let result = no_work(&s, next(&f, 2, 1, Input::Cancel {})).unwrap();
    assert_eq!(exit(&result), Reason::Error(Code::Cancelled));
    drop(s);
    let s = Sessions::recover(root, KEY).unwrap();
    assert_eq!(
        no_work(&s, next(&f, 2, 1, Input::Resume { window: 256 })).unwrap(),
        result
    );
    let closed = next(&f, 3, 2, Input::Close {});
    assert!(no_work(&s, closed).unwrap().frames.is_empty());
    drop(s);
    let s = Sessions::recover(root, KEY).unwrap();
    assert_eq!(
        no_work(&s, next(&f, 4, 1, Input::Resume { window: 256 })),
        Err(Code::PreconditionFailed)
    );
    assert!(
        no_work(&s, next(&f, 4, 2, Input::Resume { window: 256 }))
            .unwrap()
            .frames
            .is_empty()
    );
}

#[test]
fn missing_or_replaced_live_image_blocks_dispatch_and_replay() {
    for missing in [true, false] {
        let temp = directory();
        let root = temp.path();
        let s = Sessions::initialize(root, KEY).unwrap();
        let path = root.join(STATE);
        let stale = fs::read(&path).unwrap();
        let f = start("read", 256);
        execute(&s, &f);
        if missing {
            fs::remove_file(&path).unwrap();
        } else {
            // Even an authentic older image cannot replace the active writer.
            fs::write(&path, &stale).unwrap();
        }
        assert!(no_work(&s, start("increment", 256)).is_err());
        assert_eq!(no_work(&s, f), Err(Code::OutcomeUnknown));
        assert!(s.reload().is_err());
    }
}
