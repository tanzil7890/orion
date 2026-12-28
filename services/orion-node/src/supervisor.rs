//! Single-use Linux child ownership. Never resolve the runner through PATH.
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_protocol::*;
use std::{
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener},
    },
    process::{Child, Command as Spawn, Stdio},
    thread,
    time::{Duration, Instant},
};

const STARTUP: Duration = Duration::from_secs(2);
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
struct Runner {
    child: OwnedChild,
    session: Session,
}
pub(crate) struct Session {
    channel: Channel,
    sequence: u64,
    active: Option<Lease>,
    expires: Instant,
    retired: bool,
}
impl Session {
    pub(crate) fn open(
        socket: std::os::unix::net::UnixStream,
        expires: Instant,
    ) -> io::Result<Self> {
        let mut runner = Self {
            channel: Channel::new(socket, expires),
            sequence: 0,
            active: None,
            expires,
            retired: false,
        };
        if runner.call(Command::Hello {
            min: VERSION,
            max: VERSION,
        }) != Ok(Outcome::Accepted)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(runner)
    }
    pub(crate) fn call(&mut self, command: Command) -> Result<Outcome> {
        let now = Instant::now();
        if self.retired || now >= self.expires {
            return Err(Code::DeadlineExceeded);
        }
        let req = Request {
            version: VERSION,
            id: RequestId::generate(),
            sequence: self.sequence,
            deadline_ms: 1000,
            command,
        };
        req.validate(self.sequence, self.active)?;
        let hard_stop = match &req.command {
            Command::ActivateIsolated { expires_ms, .. } => {
                Some(now + remaining(*expires_ms, monotonic_ms())?)
            }
            _ => None,
        };
        let deadline = self
            .expires
            .min(now + Duration::from_millis(req.deadline_ms.into()));
        self.channel
            .until(deadline.min(hard_stop.unwrap_or(deadline)));
        // A broken exchange permanently retires this channel. A timed-out
        // caller cannot assume that a dispatched mutation did not run.
        self.retired = true;
        write_frame(&mut self.channel, &req).map_err(|_| Code::OutcomeUnknown)?;
        let reply: Reply = read_frame(&mut self.channel).map_err(|_| Code::OutcomeUnknown)?;
        let result = reply.correlate(&req)?;
        match (&req.command, &result) {
            (_, Outcome::Rejected(code)) => return Err(*code),
            (
                Command::Activate {
                    lease, lease_ms, ..
                },
                Outcome::Accepted,
            ) => {
                self.active = Some(*lease);
                self.expires = now + Duration::from_millis((*lease_ms).into());
            }
            (Command::ActivateIsolated { lease, .. }, Outcome::Accepted) => {
                self.active = Some(*lease);
                self.expires = hard_stop.ok_or(Code::Internal)?;
            }
            (Command::Hello { .. } | Command::Terminate { .. }, Outcome::Accepted)
            | (Command::Exec { .. }, Outcome::Value(_)) => {}
            _ => return Err(Code::OutcomeUnknown),
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(Code::ResourceExhausted)?;
        self.retired = matches!(req.command, Command::Terminate { .. });
        Ok(result)
    }
}

impl Runner {
    fn spawn() -> io::Result<Self> {
        if rustix::process::geteuid().is_root() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let name = RequestId::generate().to_string();
        let listener = UnixListener::bind_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)?;
        listener.set_nonblocking(true)?;
        let executable = std::env::current_exe()?.with_file_name("orion-runner");
        let mut child = OwnedChild(
            Spawn::new(executable)
                .arg(name)
                .arg(std::process::id().to_string())
                .current_dir("/")
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let expires = Instant::now() + STARTUP;
        let socket = loop {
            if child.0.try_wait()?.is_some() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if Instant::now() >= expires {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match listener.accept() {
                Ok((stream, _)) if authenticate(&stream, child.0.id()).is_ok() => break stream,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(1))
                }
                Err(e) => return Err(e),
            }
        };
        socket.set_nonblocking(false)?;
        Ok(Self {
            child,
            session: Session::open(socket, expires)?,
        })
    }
    fn terminate(mut self, lease: Lease) -> Result<()> {
        self.session.call(Command::Terminate { lease })?;
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if let Some(status) = self.child.0.try_wait().map_err(|_| Code::Unavailable)? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(Code::Unavailable)
                };
            }
            thread::sleep(Duration::from_millis(1));
        }
        Err(Code::DeadlineExceeded)
    }
}
/// One warm spare. Removing a runner from the pool transfers ownership forever.
struct Pool {
    spare: Runner,
}
impl Pool {
    fn new() -> Result<Self> {
        Ok(Self {
            spare: Runner::spawn().map_err(startup_error)?,
        })
    }
    fn take(&mut self) -> Result<Runner> {
        let next = Runner::spawn().map_err(startup_error)?;
        Ok(std::mem::replace(&mut self.spare, next))
    }
}
pub fn smoke() -> Result<()> {
    let journal =
        crate::journal::Journal::open(std::path::Path::new(".orion")).map_err(startup_error)?;
    let mut pool = Pool::new()?;
    for _ in 0..2 {
        let mut runner = pool.take()?;
        let lease = Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        };
        journal
            .begin(runner.child.0.id(), lease)
            .map_err(startup_error)?;
        runner.session.call(Command::Activate {
            lease,
            limits: Limits::new(100, 64)?,
            artifact: Artifact::DevV1,
            policy: Policy::DenyAll,
            lease_ms: 1500,
        })?;
        let old = Lease {
            fence: lease.fence.next()?,
            ..lease
        };
        if runner.session.call(Command::Terminate { lease: old }) != Err(Code::StaleFence) {
            return Err(Code::Internal);
        }
        for (fixture, value) in [
            (Fixture::Read, 0),
            (Fixture::Increment, 1),
            (Fixture::Increment, 2),
        ] {
            if runner.session.call(Command::Exec { lease, fixture })? != Outcome::Value(value) {
                return Err(Code::Internal);
            }
        }
        let pid = runner.child.0.id();
        runner.terminate(lease)?;
        journal.finish().map_err(startup_error)?;
        println!(
            "{}",
            serde_json::json!({"runner_pid":pid,"sandbox":lease.sandbox,"values":[0,1,2],"terminated":true})
        );
    }
    Ok(())
}

fn startup_error(err: io::Error) -> Code {
    eprintln!("runner startup: {:?}", err.kind());
    Code::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    #[test]
    fn malformed_runner_is_retired_and_the_next_channel_can_negotiate() {
        for size in [0, MAX_FRAME as u32 + 1, u32::MAX, 1] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let fake = thread::spawn(move || {
                let req: Request = read_frame(&mut peer).unwrap();
                if size == 1 {
                    write_frame(peer, &Reply::for_request(&req, Outcome::Accepted)).unwrap();
                } else {
                    peer.write_all(&size.to_be_bytes()).unwrap();
                }
            });
            assert_eq!(
                Session::open(client, Instant::now() + STARTUP).is_ok(),
                size == 1
            );
            fake.join().unwrap();
        }
    }
}
