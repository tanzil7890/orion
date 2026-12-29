//! Native worker. The only consumer is the pinned, separately compiled host.
use super::runtime::Flash;
use orion_errors::{Code, Result};
use orion_protocol::{Channel, flash::*, monotonic_ms, read_frame, write_frame};
use orion_runtime_api::*;
use std::{
    io,
    os::unix::net::UnixStream,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

#[path = "broker.rs"]
mod broker;
fn perform(runtime: &mut Flash, broker: &mut broker::Broker, cmd: &Command) -> Result<Streams> {
    let c = Context {
        scope: cmd.lease.scope,
        sandbox: cmd.lease.sandbox,
        generation: cmd.lease.generation,
        fence: cmd.lease.fence,
        now: monotonic_ms(),
        deadline: cmd.deadline,
        cancelled: false,
    };
    let authorized = broker.authorize(cmd)?;
    match &cmd.action {
        Action::Capability { .. } | Action::Discard | Action::CheckClone => return Ok(authorized),
        Action::Hibernate => {
            let image = runtime.checkpoint(c)?;
            broker.save(cmd, &image)?;
            runtime.terminate(c)?;
        }
        Action::Resume => runtime.resume(c, &broker.take(cmd)?)?,
        Action::Module { wasm, arg, limit } => {
            let out = runtime.module(c, wasm, *arg, *limit)?;
            return Ok(Streams {
                stdout: String::from_utf8(out.stdout).map_err(|_| Code::Internal)?,
                stderr: String::from_utf8(out.stderr).map_err(|_| Code::Internal)?,
                exit_code: out.exit_code,
            });
        }
        Action::Create => runtime.create(c)?,
        Action::Terminate => runtime.terminate(c)?,
        Action::Rewind => runtime.rewind(c)?,
        Action::Exec { component, limit } => {
            let out = runtime.exec(c, Execution::Component(component), *limit)?;
            return Ok(Streams {
                stdout: String::from_utf8(out.stdout).map_err(|_| Code::Internal)?,
                stderr: String::from_utf8(out.stderr).map_err(|_| Code::Internal)?,
                exit_code: out.exit_code,
            });
        }
    }
    Ok(Streams::default())
}
fn until(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms.saturating_sub(monotonic_ms()))
}
pub fn run() -> io::Result<()> {
    let label = std::fs::read_to_string("/proc/self/attr/current")?;
    if std::process::id() != 1
        || !matches!(rustix::process::geteuid().as_raw(), 60971 | 60972)
        || !matches!(
            label.trim(),
            "orion-flash (enforce)" | "orion-flash//&unconfined (enforce)"
        )
        || std::net::TcpListener::bind("127.0.0.1:0").is_ok()
        || std::net::UdpSocket::bind("127.0.0.1:0").is_ok()
        || std::fs::File::open("/run/orion-flash-config/identity").is_ok()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut runtime = Flash::load().map_err(|_| io::ErrorKind::Unsupported)?;
    // Never advertise a slot before the real clone and vCPU call have succeeded.
    let c = orion_testkit::runtime_conformance::context();
    let ready = runtime
        .create(c)
        .and_then(|()| runtime.exec(c, Execution::Component("read"), 1));
    if !ready.is_ok_and(|o| o.stdout == b"0") || runtime.terminate(c).is_err() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    // PID 1 in the service namespace cannot resolve the parent PID. As in
    // the fixture, only the node owns this read-only directory and socket.
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = std::fs::symlink_metadata("/control")?;
    let socket = std::fs::symlink_metadata("/control/control.sock")?;
    if !dir.is_dir()
        || dir.uid() != NODE_UID
        || dir.mode() & 0o777 != 0o750
        || !socket.file_type().is_socket()
        || socket.uid() != NODE_UID
        || socket.gid() != NODE_UID
        || socket.mode() & 0o777 != 0o660
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stream = UnixStream::connect("/control/control.sock")?;
    let abort = stream.try_clone()?;
    runtime.cancelled = Some(Arc::new(move || !idle(&abort)));
    let mut channel = Channel::new(stream, Instant::now() + Duration::from_secs(2));
    write_frame(&mut channel, &Hello::current())?;
    let mut broker = broker::Broker::default();
    let mut owner = None;
    channel.until(Instant::now() + Duration::from_secs(90));
    for sequence in 0..=MAX_CALLS + 1 {
        let cmd: Command = read_frame(&mut channel)?;
        cmd.check(owner, sequence, monotonic_ms())
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        owner = Some((cmd.lease, cmd.expires));
        // Independent of SDK interrupt progress, including load/reseed and teardown.
        let hard = until(cmd.deadline + 100);
        let (tx, rx) = mpsc::channel::<()>();
        let result = thread::scope(|scope| {
            scope.spawn(move || {
                if matches!(
                    rx.recv_timeout(hard.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    std::process::exit(124)
                }
            });
            let result = perform(&mut runtime, &mut broker, &cmd);
            drop(tx);
            result
        });
        let retire = matches!(
            cmd.action,
            Action::Terminate | Action::Discard | Action::Hibernate
        ) || !cmd.reusable(&result)
            || (matches!(cmd.action, Action::Create | Action::Resume) && result.is_err());
        channel.until(hard);
        write_frame(
            &mut channel,
            &Reply {
                sequence,
                id: cmd.id,
                result,
            },
        )?;
        if retire {
            break;
        }
        channel.until(until(cmd.expires));
    }
    Ok(())
}
