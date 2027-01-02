//! Keep child creation in a dedicated binary. A racing fork can briefly
//! inherit a sibling test's directory lock until exec even with CLOEXEC.
use orion_domain::RequestId;
use orion_errors::{Code, Result};
use orion_exec::stream::*;
use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};
mod fixture;
mod journal_fixture;
use fixture::*;
use journal_fixture::*;

#[test]
fn process_cut() {
    // The child abandons file locks and every Rust destructor at both cuts.
    // A completed start may replay bytes but cannot call the worker twice.
    if let Ok(stage) = std::env::var("ORION_REPLAY_TEST_CHILD") {
        let (path, f): (std::path::PathBuf, Frame) =
            serde_json::from_reader(std::io::stdin()).unwrap();
        let s = Sessions::initialize(&path, KEY).unwrap();
        if stage == "effect" {
            let _ = s.handle(
                OWNER,
                f,
                3000,
                |_, _, _, _| std::process::exit(42),
                |_| panic!(),
            );
            panic!("missed effect cut");
        }
        let first = execute(&s, &f);
        assert_eq!(first.frames.len(), 2);
        std::process::exit(43);
    }
    for (stage, expected) in [("effect", 42), ("reply", 43)] {
        let temp = directory();
        let root = temp.path();
        let f = start("increment", 16);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "process_cut"])
            .stdin(Stdio::piped())
            .env("ORION_REPLAY_TEST_CHILD", stage)
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &(root, &f)).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(expected));
        let bytes = fs::read(root.join(STATE)).unwrap();
        for secret in [&f.resume_token, &f.exec_id.to_string(), "private response"] {
            assert!(!bytes.windows(secret.len()).any(|b| b == secret.as_bytes()));
        }

        let s = Sessions::recover(root, KEY).unwrap();
        let resume = next(&f, 2, 2, Input::Resume { window: 256 });
        let mut wrong = resume.clone();
        wrong.resume_token = "ab".repeat(32);
        assert_eq!(no_work(&s, wrong), Err(Code::Forbidden));
        assert_eq!(
            s.handle(
                [8; 32],
                resume.clone(),
                3000,
                |_, _, _, _| panic!(),
                |_| panic!()
            ),
            Err(Code::Forbidden)
        );
        if stage == "effect" {
            assert_eq!(no_work(&s, f), Err(Code::OutcomeUnknown));
            assert_eq!(no_work(&s, resume), Err(Code::OutcomeUnknown));
        } else {
            let last = no_work(&s, resume.clone()).unwrap();
            assert_eq!(last.frames.len(), 2);
            assert_eq!(last.frames[0].sequence, 3);
            assert!(matches!(&last.frames[0].event, Event::Stdout{data} if data==" split in two"));
            assert_eq!(exit(&last), Reason::Exited);
            s.reload().unwrap();
            assert_eq!(no_work(&s, resume).unwrap(), last);
            // A previously acknowledged prefix cannot be requested after recovery.
            let old = next(&f, 3, 1, Input::Resume { window: 256 });
            assert_eq!(no_work(&s, old), Err(Code::PreconditionFailed));
            assert_eq!(no_work(&s, f), Err(Code::PreconditionFailed));
        }
    }
}
