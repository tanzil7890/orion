use orion_errors::Code;
use orion_protocol::*;
use orion_runtime_api::{Backend, Context, Execution};
use orion_runtime_fake::Fake;
use rustix::process::{self, Resource, Rlimit, Signal};
use std::{
    io::{self, ErrorKind},
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixStream},
    },
    time::{Duration, Instant},
};

fn restrict(parent: u32) -> io::Result<()> {
    if process::geteuid().is_root() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    process::set_parent_process_death_signal(Some(Signal::KILL))?;
    if process::getppid().map(|p| p.as_raw_pid() as u32) != Some(parent) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    rustix::thread::set_no_new_privs(true)?;
    process::set_dumpable_behavior(process::DumpableBehavior::NotDumpable)?;
    for (resource, limit) in [
        (Resource::Core, 0),
        (Resource::Fsize, 0),
        (Resource::Nofile, 32),
    ] {
        let n = process::getrlimit(resource)
            .current
            .unwrap_or(limit)
            .min(limit);
        process::setrlimit(
            resource,
            Rlimit {
                current: Some(n),
                maximum: Some(n),
            },
        )?;
    }
    Ok(())
}
pub fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [name, parent] = args.as_slice() else {
        return Err(ErrorKind::InvalidInput.into());
    };
    let parent = parent.parse().map_err(|_| ErrorKind::InvalidInput)?;
    restrict(parent)?;
    let socket = UnixStream::connect_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)?;
    authenticate(&socket, parent)?;
    serve(socket, false)
}

pub(crate) fn serve(socket: UnixStream, isolated: bool) -> io::Result<()> {
    let start = Instant::now();
    let mut expires = start + Duration::from_secs(if isolated { 15 } else { 5 });
    let watchdog = crate::watchdog::start(expires)?;
    let mut channel = Channel::new(socket, expires);
    let mut active = None;
    let mut backend = Fake::default();
    for sequence in 0..4096 {
        channel.until(expires);
        let request: Request = read_frame(&mut channel)?;
        let now = Instant::now();
        if now >= expires {
            return Err(ErrorKind::TimedOut.into());
        }
        let valid = request
            .validate(sequence, active)
            .and(match &request.command {
                Command::Activate { .. } if isolated => Err(Code::Forbidden),
                Command::ActivateIsolated { .. } if !isolated => Err(Code::Forbidden),
                _ => Ok(()),
            });
        if let Err(code) = valid {
            write_frame(
                &mut channel,
                &Reply::for_request(&request, Outcome::Rejected(code)),
            )?;
            return Err(ErrorKind::InvalidData.into());
        }
        let ctx = |lease: Lease| Context {
            scope: lease.scope,
            sandbox: lease.sandbox,
            generation: lease.generation,
            fence: lease.fence,
            now: start.elapsed().as_millis() as u64,
            deadline: (now - start).as_millis() as u64 + u64::from(request.deadline_ms),
            cancelled: false,
        };
        let outcome = match request.command {
            Command::Hello { .. } => Ok(Outcome::Accepted),
            Command::Activate { lease, .. } | Command::ActivateIsolated { lease, .. } => {
                let budget = match request.command {
                    Command::Activate { lease_ms, .. } => {
                        Ok(Duration::from_millis(lease_ms.into()))
                    }
                    Command::ActivateIsolated { expires_ms, .. } => {
                        remaining(expires_ms, monotonic_ms())
                    }
                    _ => unreachable!(),
                };
                let Ok(budget) = budget else {
                    write_frame(
                        &mut channel,
                        &Reply::for_request(&request, Outcome::Rejected(Code::DeadlineExceeded)),
                    )?;
                    return Err(ErrorKind::TimedOut.into());
                };
                active = Some(lease);
                expires = now + budget;
                watchdog
                    .try_send(expires)
                    .map_err(|_| ErrorKind::BrokenPipe)?;
                #[cfg(feature = "qualification")]
                if isolated {
                    crate::qualification::activating();
                }
                backend.create(ctx(lease)).map(|_| Outcome::Accepted)
            }
            Command::Exec { lease, fixture } => {
                #[cfg(feature = "qualification")]
                if isolated {
                    crate::qualification::executing()?;
                }
                let method = match fixture {
                    Fixture::Read => "read",
                    Fixture::Increment => "increment",
                };
                backend
                    .exec(ctx(lease), Execution::Component(method), 32)
                    .and_then(|result| {
                        let s = std::str::from_utf8(&result.stdout).map_err(|_| Code::Internal)?;
                        s.parse::<u64>()
                            .map(Outcome::Value)
                            .map_err(|_| Code::Internal)
                    })
            }
            // Serialized fixture calls may already have completed by cancellation.
            Command::Cancel { .. } => Err(Code::OutcomeUnknown),
            Command::Terminate { lease } => {
                backend.terminate(ctx(lease)).map(|_| Outcome::Accepted)
            }
        };
        let terminal = matches!(request.command, Command::Terminate { .. }) || outcome.is_err();
        channel.until(expires.min(now + Duration::from_millis(request.deadline_ms.into())));
        write_frame(
            &mut channel,
            &Reply::for_request(&request, outcome.unwrap_or_else(Outcome::Rejected)),
        )?;
        if terminal {
            return Ok(());
        }
    }
    Err(ErrorKind::InvalidData.into())
}
