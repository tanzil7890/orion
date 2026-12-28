use orion_protocol::{Channel, flash::*, read_frame};
use std::{
    fs, io,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

#[track_caller]
fn require(test: bool) -> io::Result<()> {
    if test {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "runner profile check {}",
                std::panic::Location::caller().line()
            ),
        ))
    }
}
/// A runner may only introduce itself from its assigned private service.
pub struct Spare {
    pub stream: UnixStream,
    pid: u32,
    unit: &'static str,
}
impl Spare {
    pub fn verify(&self) -> io::Result<()> {
        let unit = self.unit;
        let pid = self.pid;
        require(
            fs::read_to_string(format!("/proc/{pid}/cgroup"))?.trim()
                == format!("0::/system.slice/{unit}"),
        )?;
        let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
        for (k, v) in [
            ("NoNewPrivs", "1"),
            ("Seccomp", "2"),
            ("CapEff", "0000000000000000"),
            ("CapBnd", "0000000000000000"),
        ] {
            require(status.lines().any(|line| {
                line.split_once(':')
                    .is_some_and(|(a, b)| a == k && b.trim() == v)
            }))?;
        }
        require(status.lines().any(|line| {
            line.starts_with("NSpid:")
                && line
                    .split_whitespace()
                    .skip(1)
                    .eq([pid.to_string().as_str(), "1"])
        }))?;
        let base = format!("/sys/fs/cgroup/system.slice/{unit}");
        for (file, want) in [
            ("cpu.max", "100000 100000"),
            ("pids.max", "32"),
            ("memory.max", "402653184"),
            ("memory.swap.max", "0"),
        ] {
            require(fs::read_to_string(format!("{base}/{file}"))?.trim() == want)?;
        }
        require(
            fs::read_to_string(format!("{base}/io.max"))?
                .lines()
                .any(|line| {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    fields.contains(&"rbps=16000000") && fields.contains(&"wbps=16000000")
                }),
        )?;
        Ok(())
    }
    pub fn accept(stream: UnixStream) -> io::Result<Self> {
        let peer = rustix::net::sockopt::socket_peercred(&stream)?;
        require(peer.gid.as_raw() == NODE_UID)?;
        let unit = match peer.uid.as_raw() {
            60971 => "orion-flash@a.service",
            60972 => "orion-flash@b.service",
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        let slot = Self {
            pid: peer.pid.as_raw_pid() as u32,
            unit,
            stream,
        };
        slot.verify()?;
        let mut channel = Channel::new(
            slot.stream.try_clone()?,
            Instant::now() + Duration::from_secs(1),
        );
        let hello: Hello = read_frame(&mut channel)?;
        require(hello == Hello::current())?;
        Ok(slot)
    }
}
