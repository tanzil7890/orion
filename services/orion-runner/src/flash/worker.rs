//! Native worker. The only consumer is the pinned, separately compiled host.
use super::runtime::Flash;
use orion_errors::{Code, Result};
use orion_protocol::{Channel, flash::*, read_frame, write_frame};
use orion_runtime_api::*;
use std::{
    io,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "broker.rs"]
mod broker;
fn perform(runtime: &mut Flash, broker: &mut broker::Broker, cmd: &Command) -> Result<Streams> {
    let authorized = broker.authorize(cmd)?;
    // Broker I/O consumes the same budget. Never start guest work using a
    // timestamp sampled before verification or across a suspend interval.
    let now = boot_ms();
    cmd.check_limits(now)?;
    let c = Context {
        scope: cmd.lease.scope,
        sandbox: cmd.lease.sandbox,
        generation: cmd.lease.generation,
        fence: cmd.lease.fence,
        now,
        deadline: cmd.deadline,
        cancelled: false,
    };
    match &cmd.action {
        Action::Inspect | Action::Renew { .. } => {
            if runtime.inspect(c)? != orion_domain::Phase::Ready {
                return Err(Code::Unavailable);
            }
        }
        Action::Capability { .. } | Action::Discard | Action::CheckClone => return Ok(authorized),
        Action::Hibernate | Action::HibernateStored => {
            let image = runtime.checkpoint(c)?;
            let committed = broker.save(cmd, &image)?;
            runtime.terminate(c)?;
            return Ok(committed);
        }
        Action::Resume | Action::ResumeStored { .. } => {
            let image = broker.take(cmd)?;
            // Consumption and delivery of the encrypted image may have
            // exhausted the lease. Never initialize a VM on a stale clock.
            let now = boot_ms();
            cmd.check_limits(now)?;
            runtime.resume(Context { now, ..c }, &image)?;
        }
        Action::Module { wasm, arg, limit } => {
            let out = runtime.module(c, wasm, *arg, *limit)?;
            return Ok(Streams {
                stdout: String::from_utf8(out.stdout).map_err(|_| Code::Internal)?,
                stderr: String::from_utf8(out.stderr).map_err(|_| Code::Internal)?,
                exit_code: out.exit_code,
            });
        }
        Action::Create | Action::CreateStored => runtime.create(c)?,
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
    Instant::now() + Duration::from_millis(ms.saturating_sub(boot_ms()))
}

// A managed worker is a single-use process. Its own absolute stop timer
// remains armed while idle, blocked in the SDK, or awaiting a partial frame.
// An authenticated renewal can only move it forward, so waking at the old
// expiry and rechecking cannot cause a late wake-up at the new one.
fn watchdog(expires: u64) -> io::Result<Arc<AtomicU64>> {
    use rustix::thread::{ClockId, Timespec, clock_nanosleep_absolute};
    let deadline = Arc::new(AtomicU64::new(expires));
    let timer = deadline.clone();
    thread::Builder::new().spawn(move || {
        loop {
            let end = timer.load(Ordering::Acquire);
            if boot_ms() >= end {
                if timer.load(Ordering::Acquire) == end {
                    std::process::exit(124)
                }
                continue;
            }
            let at = Timespec {
                tv_sec: (end / 1000) as i64,
                tv_nsec: ((end % 1000) * 1_000_000) as i64,
            };
            if let Err(e) = clock_nanosleep_absolute(ClockId::Boottime, &at)
                && e != rustix::io::Errno::INTR
            {
                std::process::exit(124)
            }
        }
    })?;
    Ok(deadline)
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
    let mut timer = None;
    channel.until(Instant::now() + Duration::from_secs(90));
    for sequence in 0..=MAX_CALLS + 1 {
        let cmd: Command = read_frame(&mut channel)?;
        cmd.check(owner, sequence, boot_ms())
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        if owner.is_none() && cmd.assignment.is_some() {
            timer = Some(watchdog(cmd.expires)?);
        }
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
        // Only the exact broker acknowledgement and a live VM under the
        // existing grant can advance ownership. Never revive expired work.
        if cmd.assignment.is_some() && result.is_ok() {
            if let Action::Renew { until } = cmd.action {
                let timer = timer.as_ref().ok_or(io::ErrorKind::PermissionDenied)?;
                if boot_ms() >= cmd.deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                timer.store(until, Ordering::Release);
            }
            if boot_ms() >= cmd.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        let retire = matches!(
            cmd.action,
            Action::Terminate | Action::Discard | Action::Hibernate | Action::HibernateStored
        ) || !cmd.reusable(&result)
            || (matches!(
                cmd.action,
                Action::Create
                    | Action::Resume
                    | Action::Renew { .. }
                    | Action::Inspect
                    | Action::CreateStored
                    | Action::ResumeStored { .. }
            ) && result.is_err());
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
        owner = Some(cmd.next_owner(owner));
        channel.until(until(cmd.accepted_expiry()));
    }
    Ok(())
}
