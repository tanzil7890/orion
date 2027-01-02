//! A dedicated client inside the second disposable Linux system. Its private
//! serial input carries one credential and cursor. Never print a payload.
#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("Linux peer credentials required");
}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use orion_domain::RequestId;
    use orion_edge::{Batch, Frame, Input, Request};
    use orion_exec::stream::{Event, Reason};
    use orion_protocol::{Channel, read_frame, write_frame};
    use rustix::{net::sockopt::socket_peercred, process::geteuid};
    use std::{
        io::{self, BufRead, Read, Write},
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };

    fn exchange(token: &str, frame: Frame) -> io::Result<Batch> {
        let id = frame.exec_id;
        let socket = UnixStream::connect("/run/orion-edge/exec.sock")?;
        assert_eq!(socket_peercred(&socket)?.uid.as_raw(), 60976);
        let mut conn = Channel::new(socket, Instant::now() + Duration::from_secs(4));
        write_frame(
            &mut conn,
            &Request {
                token: token.to_owned(),
                frame,
            },
        )?;
        let reply: serde_json::Value = read_frame(conn)?;
        let batch: Batch = serde_json::from_value(reply["batch"].clone())
            .map_err(|_| io::ErrorKind::InvalidData)?;
        assert_eq!(batch.exec_id, id);
        assert_eq!(batch.version, 1);
        Ok(batch)
    }

    assert_eq!(geteuid().as_raw(), 60977);
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    println!("ORION_REMOTE_READY {}", boot.trim());
    io::stdout().flush()?;
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take(4096)
        .read_until(b'\n', &mut input)?;
    let (token, resume, identity): (String, Frame, String) =
        serde_json::from_slice(&input).map_err(|_| io::ErrorKind::InvalidData)?;
    assert_eq!(identity.len(), 32);
    assert!(matches!(resume.event, Input::Resume { .. }));
    let rest = exchange(&token, resume)?;
    let [data, exit] = rest.frames.as_slice() else {
        panic!("missing replay")
    };
    assert_eq!((data.sequence, exit.sequence), (3, 4));
    assert!(matches!(&data.event, Event::Stdout { data } if data == &identity[16..]));
    assert!(matches!(
        exit.event,
        Event::Exit {
            code: Some(0),
            reason: Reason::Exited,
            stdout_bytes: 32,
            stderr_bytes: 0,
            ..
        }
    ));
    let call = Frame {
        version: 1,
        exec_id: RequestId::generate(),
        resume_token: format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ),
        sequence: 1,
        ack_sequence: 0,
        event: Input::Start {
            component: "read".into(),
            timeout_ms: 500,
            limit: 64,
            window: 64,
        },
    };
    let result = exchange(&token, call)?;
    let [_, data, exit] = result.frames.as_slice() else {
        panic!("missing worker output")
    };
    assert!(matches!(&data.event, Event::Stdout { data } if data == "1"));
    assert!(matches!(
        exit.event,
        Event::Exit {
            code: Some(0),
            reason: Reason::Exited,
            ..
        }
    ));
    println!("ORION_REMOTE_PASS");
    Ok(())
}
