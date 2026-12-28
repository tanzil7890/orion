//! Orion local control frames. No tenant payloads or host paths on this channel.
mod framing;
mod isolation;
pub use isolation::*;
mod messages;
pub use framing::*;
pub use messages::*;

#[cfg(target_os = "linux")]
pub fn authenticate(stream: &std::os::unix::net::UnixStream, pid: u32) -> std::io::Result<()> {
    use rustix::{net::sockopt::socket_peercred, process::geteuid};
    let peer = socket_peercred(stream)?;
    if peer.pid.as_raw_pid() as u32 != pid || peer.uid != geteuid() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
