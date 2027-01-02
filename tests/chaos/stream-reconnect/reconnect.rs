//! Deterministic failure cuts at the trusted dispatch boundary.
use super::*;
use std::{sync::mpsc, thread};

const OWNER: [u8; 32] = [7; 32];

fn start(component: &str, window: usize) -> Frame {
    Frame {
        version: 1,
        exec_id: RequestId::generate(),
        resume_token: "a5".repeat(32),
        sequence: 1,
        ack_sequence: 0,
        event: Input::Start {
            component: component.to_owned(),
            timeout_ms: 3000,
            limit: 256,
            window,
        },
    }
}

fn next(f: &Frame, sequence: u32, ack_sequence: u32, event: Input) -> Frame {
    Frame {
        sequence,
        ack_sequence,
        event,
        ..f.clone()
    }
}

fn no_work(sessions: &Sessions, frame: Frame) -> Result<Batch> {
    sessions.handle(
        OWNER,
        frame,
        3000,
        |_, _, _, _| panic!("unexpected dispatch"),
        |_| panic!("unexpected cancellation"),
    )
}

fn success(stdout: &str) -> Output {
    Output {
        stdout: stdout.into(),
        stderr: String::new(),
        exit_code: 0,
    }
}

fn exit(batch: &Batch) -> Reason {
    let Event::Exit { reason, .. } = batch.frames.last().unwrap().event else {
        panic!("missing terminal event")
    };
    reason
}

#[test]
fn lost_start_and_repeated_resume_never_dispatch_twice() {
    let s = Sessions::default();
    let f = start("increment", 256);
    let batch = s
        .handle(
            OWNER,
            f.clone(),
            500,
            |id, command, limit, timeout| {
                assert_eq!(id, f.exec_id);
                assert_eq!(command, "increment");
                assert_eq!(limit, 256);
                assert!((10..=500).contains(&timeout));
                Ok(success("1"))
            },
            |_| panic!(),
        )
        .unwrap();
    assert_eq!(no_work(&s, f.clone()).unwrap(), batch);
    let resumed = next(&f, 1, 0, Input::Resume { window: 256 });
    assert_eq!(no_work(&s, resumed.clone()).unwrap(), batch);
    assert_eq!(no_work(&s, resumed).unwrap(), batch);

    let mut changed = f.clone();
    changed.event = start("identity", 256).event;
    assert_eq!(no_work(&s, changed), Err(Code::IdempotencyKeyReused));
    let close = next(&f, 2, 3, Input::Close {});
    assert!(no_work(&s, close).unwrap().frames.is_empty());
    assert_eq!(no_work(&s, f), Err(Code::PreconditionFailed));
}

#[test]
fn byte_window_does_not_split_utf8_or_skip_unacknowledged_data() {
    let s = Sessions::default();
    let f = start("read", 0);
    let batch = s
        .handle(
            OWNER,
            f.clone(),
            500,
            |_, _, _, _| {
                Ok(Output {
                    stdout: format!("{}🔒{}", "a".repeat(15), "b".repeat(12)),
                    stderr: "last".into(),
                    exit_code: 1,
                })
            },
            |_| panic!(),
        )
        .unwrap();
    assert_eq!(batch.frames.len(), 1);
    assert_eq!(
        no_work(&s, next(&f, 2, 2, Input::Heartbeat {})),
        Err(Code::InvalidArgument)
    );
    let update = next(&f, 2, 1, Input::WindowUpdate { window: 16 });
    let first = no_work(&s, update.clone()).unwrap();
    assert_eq!(first.frames.len(), 1);
    assert_eq!(first.frames[0].sequence, 2);
    assert!(matches!(&first.frames[0].event, Event::Stdout{data} if data == &"a".repeat(15)));
    assert_eq!(no_work(&s, update).unwrap(), first);
    let resume = |seq, ack| next(&f, seq, ack, Input::Resume { window: 16 });
    assert_eq!(no_work(&s, resume(2, 1)).unwrap(), first);
    let second = no_work(&s, resume(3, 2)).unwrap();
    assert_eq!(second.frames.len(), 1);
    assert_eq!(second.frames[0].sequence, 3);
    assert!(
        matches!(&second.frames[0].event, Event::Stdout{data} if data == &format!("🔒{}", "b".repeat(12)))
    );
    assert_eq!(no_work(&s, resume(4, 1)), Err(Code::PreconditionFailed));
    let final_batch = no_work(&s, resume(4, 3)).unwrap();
    assert_eq!(final_batch.frames.len(), 2);
    assert_eq!(final_batch.frames[0].sequence, 4);
    assert!(matches!(&final_batch.frames[0].event, Event::Stderr{data} if data == "last"));
    assert_eq!(final_batch.frames[1].sequence, 5);
    assert_eq!(exit(&final_batch), Reason::Exited);
}

#[test]
fn reconnect_requires_exact_owner_and_private_resume_token() {
    let s = Sessions::default();
    let f = start("echo", 256);
    no_work(&s, f.clone()).unwrap();
    let resume = next(&f, 2, 0, Input::Resume { window: 256 });
    assert_eq!(
        s.handle(
            [8; 32],
            resume.clone(),
            500,
            |_, _, _, _| panic!(),
            |_| panic!()
        ),
        Err(Code::Forbidden)
    );
    let mut wrong = resume.clone();
    wrong.resume_token = "b5".repeat(32);
    assert_eq!(no_work(&s, wrong), Err(Code::Forbidden));
    assert_eq!(
        no_work(&Sessions::default(), resume.clone()),
        Err(Code::NotFound)
    );
    assert_eq!(no_work(&s, resume).unwrap().frames.len(), 1);
}

#[test]
fn ordered_stdin_is_bounded_across_retries_and_reconnects() {
    let s = Sessions::default();
    let f = start("echo", 256);
    no_work(&s, f.clone()).unwrap();
    let stdin = |seq, data: &str, end| {
        next(
            &f,
            seq,
            1,
            Input::Stdin {
                data: data.into(),
                end,
            },
        )
    };
    assert_eq!(
        no_work(&s, stdin(3, "out of order", true)),
        Err(Code::Conflict)
    );
    let partial = stdin(2, &"a".repeat(127), false);
    let input_ack = no_work(&s, partial.clone()).unwrap();
    assert_eq!(input_ack.next_sequence, 3);
    assert!(input_ack.frames.is_empty());
    assert_eq!(no_work(&s, partial).unwrap(), input_ack);
    assert_eq!(no_work(&s, stdin(2, "other", false)), Err(Code::Conflict));
    assert_eq!(no_work(&s, stdin(3, "é", true)), Err(Code::PayloadTooLarge));
    let last = stdin(3, "!", true);
    let completed = s
        .handle(
            OWNER,
            last.clone(),
            500,
            |_, name, _, _| {
                assert_eq!(name, format!("echo:{}!", "a".repeat(127)));
                Ok(success(&name[5..]))
            },
            |_| panic!(),
        )
        .unwrap();
    assert_eq!(exit(&completed), Reason::Exited);
    assert_eq!(no_work(&s, last).unwrap(), completed);
    assert_eq!(no_work(&s, stdin(4, "extra", true)), Err(Code::Conflict));
}

#[test]
fn no_start_or_stdin_after_cancel_or_expiry() {
    for action in [Input::Cancel {}, Input::Close {}] {
        let s = Sessions::default();
        let f = start("echo", 256);
        no_work(&s, f.clone()).unwrap();
        let batch = no_work(&s, next(&f, 2, 1, action)).unwrap();
        assert_eq!(exit(&batch), Reason::Error(Code::Cancelled));
        let stdin = next(
            &f,
            3,
            1,
            Input::Stdin {
                data: "late".into(),
                end: true,
            },
        );
        assert_eq!(no_work(&s, stdin), Err(Code::Conflict));
    }

    let s = Sessions::default();
    let f = start("echo", 256);
    assert_eq!(
        s.handle(OWNER, f.clone(), 9, |_, _, _, _| panic!(), |_| panic!()),
        Err(Code::DeadlineExceeded)
    );
    no_work(&s, f.clone()).unwrap();
    s.0.lock()
        .unwrap()
        .sessions
        .get_mut(&f.exec_id)
        .unwrap()
        .deadline = Instant::now();
    let stdin = next(
        &f,
        2,
        1,
        Input::Stdin {
            data: "late".into(),
            end: true,
        },
    );
    let batch = no_work(&s, stdin).unwrap();
    assert_eq!(exit(&batch), Reason::Error(Code::DeadlineExceeded));
}

#[test]
fn cancellation_can_interrupt_a_live_dispatch_and_fences_the_reply() {
    let s = Sessions::default();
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
            .handle(
                OWNER,
                cancel.clone(),
                500,
                |_, _, _, _| panic!(),
                |id| {
                    assert_eq!(id, f.exec_id);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(exit(&batch), Reason::Error(Code::Cancelled));
        assert_eq!(no_work(&s, cancel).unwrap(), batch);
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap(), batch);
    });
}

#[test]
fn a_failed_cancellation_never_fabricates_a_cancelled_exit() {
    let s = Sessions::default();
    let f = start("read", 256);
    let result = s
        .handle(
            OWNER,
            f.clone(),
            500,
            |_, _, _, _| {
                let cancel = next(&f, 2, 0, Input::Cancel {});
                assert_eq!(
                    s.handle(
                        OWNER,
                        cancel,
                        500,
                        |_, _, _, _| panic!(),
                        |_| Err(Code::NotFound)
                    ),
                    Err(Code::OutcomeUnknown)
                );
                Ok(success("0"))
            },
            |_| panic!(),
        )
        .unwrap();
    assert_eq!(exit(&result), Reason::Exited);
}

#[test]
fn late_worker_completion_cannot_publish_success() {
    let s = Sessions::default();
    let f = start("increment", 256);
    let reply = s
        .handle(
            OWNER,
            f.clone(),
            500,
            |_, _, _, _| {
                s.0.lock()
                    .unwrap()
                    .sessions
                    .get_mut(&f.exec_id)
                    .unwrap()
                    .deadline = Instant::now();
                Ok(success("1"))
            },
            |_| panic!(),
        )
        .unwrap();
    assert_eq!(reply.frames.len(), 2);
    assert_eq!(exit(&reply), Reason::Error(Code::DeadlineExceeded));
}

#[test]
fn stale_callback_never_crosses_an_expired_identifier() {
    let s = Sessions::default();
    let f = start("read", 256);
    let result = s.handle(
        OWNER,
        f.clone(),
        500,
        |_, _, _, _| {
            let mut table = s.0.lock().unwrap();
            let now = Instant::now() + Duration::from_secs(HISTORY_SECS + 1);
            let new_session = table.open([9; 32], &f, now, 500).unwrap();
            assert_eq!(new_session.owner, [9; 32]);
            Ok(success("0"))
        },
        |_| panic!(),
    );
    assert_eq!(result, Err(Code::OutcomeUnknown));
}

#[test]
fn slow_sessions_have_a_fixed_cap_and_expired_replay_reports_loss() {
    let s = Sessions::default();
    let f = start("echo", 0);
    no_work(&s, f.clone()).unwrap();
    for _ in 1..MAX_SESSIONS {
        no_work(&s, start("echo", 0)).unwrap();
    }
    assert_eq!(no_work(&s, start("echo", 0)), Err(Code::ResourceExhausted));
    let mut table = s.0.lock().unwrap();
    let now = Instant::now() + Duration::from_secs(MAX_TIMEOUT_MS / 1000 + REPLAY_SECS + 1);
    let resume = next(&f, 2, 0, Input::Resume { window: 256 });
    assert!(matches!(
        table.open(OWNER, &resume, now, 500),
        Err(Code::NotFound)
    ));
    assert!(matches!(
        table.open(OWNER, &f, now, 500),
        Err(Code::PreconditionFailed)
    ));
    assert!(table.sessions.is_empty());
    assert_eq!(table.seen.len(), MAX_SESSIONS);
}

#[cfg(all(feature = "dev-replay", unix))]
#[path = "durable.rs"]
mod durable;
