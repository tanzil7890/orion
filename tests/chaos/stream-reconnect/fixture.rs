use super::*;

pub(super) const OWNER: [u8; 32] = [7; 32];

pub(super) fn start(component: &str, window: usize) -> Frame {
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

pub(super) fn next(f: &Frame, sequence: u32, ack_sequence: u32, event: Input) -> Frame {
    Frame {
        sequence,
        ack_sequence,
        event,
        ..f.clone()
    }
}

pub(super) fn no_work(sessions: &Sessions, frame: Frame) -> Result<Batch> {
    sessions.handle(
        OWNER,
        frame,
        3000,
        |_, _, _, _| panic!("unexpected dispatch"),
        |_| panic!("unexpected cancellation"),
    )
}

pub(super) fn success(stdout: &str) -> Output {
    Output {
        stdout: stdout.into(),
        stderr: String::new(),
        exit_code: 0,
    }
}

pub(super) fn exit(batch: &Batch) -> Reason {
    let Event::Exit { reason, .. } = batch.frames.last().unwrap().event else {
        panic!("missing terminal event")
    };
    reason
}
