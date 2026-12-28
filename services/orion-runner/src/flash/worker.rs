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

fn perform(runtime: &mut Flash, cmd: &Command) -> Result<Streams> {
    let c = Context {
        scope: cmd.lease.scope,
        sandbox: cmd.lease.sandbox,
        generation: cmd.lease.generation,
        fence: cmd.lease.fence,
        now: monotonic_ms(),
        deadline: cmd.deadline,
        cancelled: false,
    };
    match &cmd.action {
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
    let mut runtime = Flash::load().map_err(|_| io::ErrorKind::Unsupported)?;
    // Never advertise a slot before the real clone and vCPU call have succeeded.
    let c = orion_testkit::runtime_conformance::context();
    let ready = runtime
        .create(c)
        .and_then(|()| runtime.exec(c, Execution::Component("read"), 1));
    if !ready.is_ok_and(|o| o.stdout == b"0") || runtime.terminate(c).is_err() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let stream = UnixStream::connect("/control/control.sock")?;
    // Peer PID may be invisible across the private PID namespace.
    if rustix::net::sockopt::socket_peercred(&stream)?.uid.as_raw() != NODE_UID {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let abort = stream.try_clone()?;
    runtime.cancelled = Some(Arc::new(move || !idle(&abort)));
    let mut channel = Channel::new(stream, Instant::now() + Duration::from_secs(2));
    write_frame(&mut channel, &Hello::current())?;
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
            let result = perform(&mut runtime, &cmd);
            drop(tx);
            result
        });
        let retire = matches!(cmd.action, Action::Terminate)
            || !matches!(result, Ok(_) | Err(Code::ResourceExhausted))
            || (matches!(cmd.action, Action::Create) && result.is_err());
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
