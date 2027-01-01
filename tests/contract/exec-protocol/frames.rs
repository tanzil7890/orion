//! Public wire contract checks independent of any guest or database.
use crate::stream::*;
use orion_domain::RequestId;
use orion_errors::{Code, Result};
use serde_json::json;

fn start() -> Frame {
    Frame {
        version: 1,
        exec_id: RequestId::generate(),
        resume_token: "a5".repeat(32),
        sequence: 1,
        ack_sequence: 0,
        event: Input::Start {
            component: "read".into(),
            timeout_ms: 500,
            limit: 256,
            window: 256,
        },
    }
}

fn call(frame: Frame, output: Result<Output>) -> Batch {
    Sessions::default()
        .handle([7; 32], frame, 100, |_, _, _, _| output, |_| panic!())
        .unwrap()
}

#[test]
fn reject_unknown_capabilities_and_unrecognized_fields() {
    let mut message = serde_json::to_value(start()).unwrap();
    let original = message["event"].clone();
    for event in [
        json!({"type":"signal","signal":9}),
        json!({"type":"terminal_resize","rows":25}),
        json!({"type":"heartbeat","token":"extra"}),
        json!({"type":"cancel","force":true}),
        json!({"type":"stdin","data":"a"}),
    ] {
        message["event"] = event;
        assert!(serde_json::from_value::<Frame>(message.clone()).is_err());
    }
    message["event"] = original;
    message["event"]["env"] = json!({"token":"private"});
    assert!(serde_json::from_value::<Frame>(message).is_err());
    for name in ["", "spin", "echo:direct", "read\n", "/bin/true"] {
        let mut frame = start();
        let Input::Start { component, .. } = &mut frame.event else {
            unreachable!()
        };
        *component = name.into();
        assert_eq!(frame.validate(), Err(Code::UnsupportedCapability));
    }
}

#[test]
fn validate_before_allocation_or_dispatch() {
    let message = serde_json::to_value(start()).unwrap();
    for (path, value) in [
        ("version", json!(2)),
        ("sequence", json!(0)),
        ("sequence", json!(2)),
        ("ack_sequence", json!(1)),
        ("resume_token", json!("ff".repeat(31))),
        ("resume_token", json!("AA".repeat(32))),
        ("resume_token", json!("00".repeat(32))),
        ("timeout_ms", json!(9)),
        ("timeout_ms", json!(3001)),
        ("limit", json!(0)),
        ("limit", json!(257)),
        ("window", json!(257)),
    ] {
        let mut altered = message.clone();
        if altered.get(path).is_some() {
            altered[path] = value;
        } else {
            altered["event"][path] = value;
        }
        let frame: Frame = serde_json::from_value(altered).unwrap();
        assert_eq!(frame.validate(), Err(Code::InvalidArgument), "{path}");
    }
    let mut frame = start();
    frame.event = Input::Stdin {
        data: "🔒".repeat(33),
        end: true,
    };
    assert_eq!(frame.validate(), Err(Code::PayloadTooLarge));
    let debug = format!("{frame:?}");
    assert!(!debug.contains(&frame.resume_token));
    assert!(!debug.contains("🔒"));
}

#[test]
fn status_data_and_timed_terminal_metadata_round_trip() {
    let frame = start();
    let batch = call(
        frame.clone(),
        Ok(Output {
            stdout: "prefix".into(),
            stderr: "denied".into(),
            exit_code: 1,
        }),
    );
    let value = serde_json::to_value(&batch).unwrap();
    assert_eq!(value["exec_id"], json!(frame.exec_id));
    assert_eq!(value["next_sequence"], 2);
    assert_eq!(
        value["frames"][0],
        json!({
            "sequence":1,"stream_id":0,"event":{"type":"status","state":"started"}
        })
    );
    for (idx, name, data) in [(1, "stdout", "prefix"), (2, "stderr", "denied")] {
        assert_eq!(
            value["frames"][idx],
            json!({
                "sequence":idx+1,"stream_id":idx,"event":{"type":name,"data":data}
            })
        );
    }
    let exit = &value["frames"][3]["event"];
    assert_eq!(exit["type"], "exit");
    assert_eq!(exit["reason"], "exited");
    assert_eq!(exit["code"], 1);
    assert!(exit["signal"].is_null());
    for name in ["started_ms", "ended_ms", "duration_us"] {
        assert!(exit[name].is_u64());
    }
    assert_eq!(exit["stdout_bytes"], 6);
    assert_eq!(exit["stderr_bytes"], 6);
    assert_eq!(serde_json::from_value::<Batch>(value).unwrap(), batch);
}

#[test]
fn worker_errors_cannot_inject_outputs_or_unbounded_replies() {
    for result in [
        Ok(Output {
            stdout: "a".repeat(256),
            stderr: "b".into(),
            exit_code: 0,
        }),
        Ok(Output {
            stdout: "a".into(),
            stderr: "".into(),
            exit_code: 2,
        }),
        Err(Code::OutcomeUnknown),
    ] {
        let batch = call(start(), result);
        let data = serde_json::to_value(&batch).unwrap();
        assert_eq!(batch.frames.len(), 2);
        let exit = &data["frames"][1]["event"];
        assert_eq!(exit["reason"], "outcome_unknown");
        assert!(exit["code"].is_null());
        assert_eq!(serde_json::from_value::<Batch>(data).unwrap(), batch);
    }
    let batch = call(
        start(),
        Ok(Output {
            stdout: "\0".repeat(128),
            stderr: "\0".repeat(128),
            exit_code: 0,
        }),
    );
    assert!(serde_json::to_vec(&batch).unwrap().len() <= 8192);
    assert_eq!(batch.frames.len(), 18);
}
