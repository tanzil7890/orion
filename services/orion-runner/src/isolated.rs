//! A root-owned service definition supplies the namespaces and read-only
//! control directory. PID 1 cannot resolve a peer PID in the parent namespace.
use rustix::process::{self, Resource};
use std::{
    fs, io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    time::{Duration, Instant},
};
const SOCKET: &str = "/control/control.sock";

fn require(ok: bool, message: &'static str) -> io::Result<()> {
    if !ok {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, message));
    }
    Ok(())
}

fn verify() -> io::Result<()> {
    require(
        std::process::id() == 1 && matches!(process::geteuid().as_raw(), 60871 | 60872),
        "unexpected slot identity",
    )?;
    let profile = fs::read_to_string("/proc/self/attr/current")?;
    eprintln!("fixture security label {}", profile.trim());
    require(
        matches!(
            profile.trim(),
            "orion-fixture (enforce)" | "orion-fixture//&unconfined (enforce)"
        ) && fs::File::open("/policy-canary")
            .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied),
        "fixture profile not enforced",
    )?;
    let status = fs::read_to_string("/proc/self/status")?;
    for (key, value) in [
        ("NoNewPrivs", "1"),
        ("Seccomp", "2"),
        ("CapBnd", "0000000000000000"),
        ("CapEff", "0000000000000000"),
    ] {
        require(
            status.lines().any(|l| {
                l.split_once(':')
                    .is_some_and(|(k, v)| k == key && v.trim() == value)
            }),
            "unsafe process status",
        )?;
    }
    for (resource, max) in [
        (Resource::Core, 0),
        (Resource::Nofile, 32),
        (Resource::Fsize, 8 * 1024 * 1024),
    ] {
        require(
            process::getrlimit(resource).maximum == Some(max),
            "unexpected hard limit",
        )?;
    }
    let tmp = rustix::fs::statvfs("/tmp")?;
    require(
        tmp.f_blocks.checked_mul(tmp.f_frsize) == Some(4 * 1024 * 1024),
        "scratch quota",
    )?;
    for path in [
        "/etc/orion/credentials",
        "/etc/orion/node-config.toml",
        "/var/lib/orion-node/.orion",
        "/dev/kvm",
        "/run/systemd/private",
        "/proc/1/root/etc/orion/credentials",
    ] {
        require(fs::File::open(path).is_err(), "protected path visible")?;
    }
    require(
        std::net::TcpListener::bind("127.0.0.1:0").is_err()
            && std::net::UdpSocket::bind("127.0.0.1:0").is_err(),
        "IP sockets available",
    )?;
    process::set_dumpable_behavior(process::DumpableBehavior::NotDumpable)?;
    Ok(())
}

pub fn start() -> io::Result<()> {
    verify()?;
    #[cfg(feature = "qualification")]
    crate::qualification::before_connect()?;
    // Only the node can modify this directory. The service binds it read-only.
    let dir = fs::symlink_metadata("/control")?;
    require(
        dir.is_dir() && dir.uid() == 60870 && dir.mode() & 0o777 == 0o750,
        "control directory",
    )?;
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        match fs::symlink_metadata(SOCKET) {
            Ok(file) if file.mode() & 0o777 == 0o660 => {
                require(
                    file.file_type().is_socket() && file.uid() == 60870 && file.gid() == 60870,
                    "socket owner",
                )?;
                break;
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        require(Instant::now() < until, "control socket timeout")?;
        std::thread::sleep(Duration::from_millis(10));
    }
    let socket = UnixStream::connect(SOCKET)?;
    #[cfg(feature = "qualification")]
    crate::qualification::connected(&socket)?;
    crate::instance::serve(socket, true)
}
