//! Two fixed single-use services. Only the service manager can start them.
//! This supervisor has no signal, mount, root or cgroup delegation privilege.
use crate::{journal::Journal, supervisor::Session};
use orion_domain::{Fence, Generation, OrganizationId, ProjectId, SandboxId, Scope};
use orion_errors::Code;
use orion_protocol::*;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/orion-node/control.sock";
const UID: u32 = 60870;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    fn service(self) -> &'static str {
        match self {
            Self::A => "orion-runner@a.service",
            Self::B => "orion-runner@b.service",
        }
    }
    pub fn group(self) -> PathBuf {
        Path::new("/sys/fs/cgroup/system.slice").join(self.service())
    }
    fn check_limits(self) -> io::Result<()> {
        let group = self.group();
        for (name, want) in [
            ("cpu.max", "10000 100000"),
            ("pids.max", "16"),
            ("memory.max", "67108864"),
            ("memory.swap.max", "0"),
        ] {
            require(fs::read_to_string(group.join(name))?.trim() == want, name)?;
        }
        let io = fs::read_to_string(group.join("io.max"))?;
        require(
            io.lines().any(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                fields.contains(&"rbps=16000000") && fields.contains(&"wbps=16000000")
            }),
            "missing disk bandwidth cap",
        )
    }
}

fn require(ok: bool, what: &str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            what.to_owned(),
        ))
    }
}

struct Spare {
    slot: Slot,
    pid: u32,
    session: Session,
}
impl Spare {
    fn verify(slot: Slot, pid: u32) -> io::Result<()> {
        let group = fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
        require(
            group.trim() == format!("0::/system.slice/{}", slot.service()),
            "runner cgroup",
        )?;
        let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
        for (field, expected) in [
            ("NoNewPrivs", "1"),
            ("Seccomp", "2"),
            ("CapEff", "0000000000000000"),
            ("CapBnd", "0000000000000000"),
        ] {
            require(
                status.lines().any(|line| {
                    line.split_once(':')
                        .is_some_and(|(key, v)| key == field && v.trim() == expected)
                }),
                field,
            )?;
        }
        require(
            status.lines().any(|line| {
                line.starts_with("NSpid:")
                    && line
                        .split_whitespace()
                        .skip(1)
                        .eq([pid.to_string().as_str(), "1"])
            }),
            "private PID namespace",
        )?;
        slot.check_limits()
    }
    fn accept(socket: UnixStream, until: Instant) -> io::Result<(Slot, Option<Self>)> {
        let cred = rustix::net::sockopt::socket_peercred(&socket)?;
        let slot = match cred.uid.as_raw() {
            60871 => Slot::A,
            60872 => Slot::B,
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        require(cred.gid.as_raw() == UID, "socket group")?;
        socket.set_nonblocking(false)?;
        let pid = cred.pid.as_raw_pid() as u32;
        Self::verify(slot, pid)?;
        let spare = match Session::open(socket, until) {
            Ok(session) => Some(Self { slot, pid, session }),
            Err(_) => {
                eprintln!("quarantined malformed runner {slot:?}");
                None
            }
        };
        Ok((slot, spare))
    }
    fn activate(mut self, journal: &Journal) -> io::Result<()> {
        Self::verify(self.slot, self.pid)?;
        let lease = Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        };
        journal.begin_slot(self.pid, lease, Some(self.slot))?;
        let session = &mut self.session;
        let activate = Command::ActivateIsolated {
            lease,
            profile: Profile::fixture().map_err(runtime)?,
            expires_ms: monotonic_ms() + 2500,
        };
        session.call(activate.clone()).map_err(runtime)?;
        require(
            session.call(activate) == Err(Code::Conflict),
            "activation replay",
        )?;
        for stale in [
            Lease {
                fence: lease.fence.next().map_err(runtime)?,
                ..lease
            },
            Lease {
                generation: lease.generation.next().map_err(runtime)?,
                ..lease
            },
        ] {
            require(
                session.call(Command::Terminate { lease: stale }) == Err(Code::StaleFence),
                "stale mutation",
            )?;
        }
        for (fixture, want) in [
            (Fixture::Read, 0),
            (Fixture::Increment, 1),
            (Fixture::Increment, 2),
        ] {
            require(
                session
                    .call(Command::Exec { lease, fixture })
                    .map_err(runtime)?
                    == Outcome::Value(want),
                "unexpected fixture result",
            )?;
        }
        session
            .call(Command::Terminate { lease })
            .map_err(runtime)?;
        drop(self.session);
        let until = Instant::now() + Duration::from_secs(3);
        while self.slot.group().try_exists()? {
            require(Instant::now() < until, "cgroup cleanup timeout")?;
            thread::sleep(Duration::from_millis(10));
        }
        journal.finish()?;
        println!(
            "isolated slot {:?} completed [0,1,2], fenced and released",
            self.slot
        );
        Ok(())
    }
}
fn runtime(code: Code) -> io::Error {
    io::Error::other(format!("exchange failed {code:?}"))
}

pub fn run(recover_only: bool) -> io::Result<()> {
    require(
        rustix::process::geteuid().as_raw() == UID,
        "unexpected node identity",
    )?;
    let journal = Journal::open(Path::new("/var/lib/orion-node/.orion"))?;
    if recover_only {
        for slot in [Slot::A, Slot::B] {
            require(!slot.group().try_exists()?, "unresolved prior slot")?;
        }
        return Ok(());
    }
    crate::host::fixture_preflight()?;
    let listener = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o660))?;
    listener.set_nonblocking(true)?;
    let until = Instant::now() + Duration::from_secs(12);
    let mut pool = Vec::with_capacity(2);
    let mut seen = Vec::with_capacity(2);
    while seen.len() < 2 {
        require(Instant::now() < until, "runner pool startup timeout")?;
        match listener.accept() {
            Ok((socket, _)) => {
                let (slot, spare) = Spare::accept(socket, until)?;
                require(!seen.contains(&slot), "duplicate runner")?;
                seen.push(slot);
                pool.extend(spare);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => return Err(e),
        }
    }
    drop(listener);
    fs::remove_file(SOCKET)?;
    require(!pool.is_empty(), "no healthy runner")?;
    pool.sort_by_key(|p| p.slot == Slot::B);
    for runner in pool {
        runner.activate(&journal)?;
    }
    Ok(())
}
