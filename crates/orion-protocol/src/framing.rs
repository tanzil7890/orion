use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, ErrorKind, Read, Write};
pub const MAX_FRAME: usize = 8192;
/// Input must be an already authenticated, deadline-bounded byte stream.
pub fn read_frame<T: DeserializeOwned>(mut source: impl Read) -> io::Result<T> {
    let mut header = [0; 4];
    source.read_exact(&mut header)?;
    let size = u32::from_be_bytes(header) as usize;
    if !(1..=MAX_FRAME).contains(&size) {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    source.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(|_| ErrorKind::InvalidData.into())
}
pub fn write_frame<T: Serialize>(mut dest: impl Write, msg: &T) -> io::Result<()> {
    let mut output = [0_u8; MAX_FRAME];
    let mut buffer = io::Cursor::new(&mut output[..]);
    serde_json::to_writer(&mut buffer, msg).map_err(|_| ErrorKind::InvalidInput)?;
    let len = buffer.position() as usize;
    dest.write_all(&(len as u32).to_be_bytes())?;
    dest.write_all(&output[..len])?;
    dest.flush()
}

#[cfg(unix)]
pub struct Channel {
    stream: std::os::unix::net::UnixStream,
    deadline: std::time::Instant,
}
#[cfg(unix)]
impl Channel {
    pub fn new(stream: std::os::unix::net::UnixStream, deadline: std::time::Instant) -> Self {
        Self { stream, deadline }
    }
    pub fn until(&mut self, deadline: std::time::Instant) {
        self.deadline = deadline
    }
    fn remaining(&self) -> io::Result<std::time::Duration> {
        self.deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(ErrorKind::TimedOut.into())
    }
}
#[cfg(unix)]
impl Read for Channel {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Err(error) = self.stream.set_read_timeout(Some(self.remaining()?)) {
            // Darwin rejects SO_RCVTIMEO with EINVAL after the peer closes
            // even when its final frame is still queued. Consume only bytes
            // available now. Never fall back to an unbounded blocking read.
            #[cfg(target_os = "macos")]
            if error.raw_os_error() == Some(rustix::io::Errno::INVAL.raw_os_error()) {
                self.remaining()?;
                let (count, _) =
                    rustix::net::recv(&self.stream, buf, rustix::net::RecvFlags::DONTWAIT)?;
                return Ok(count);
            }
            return Err(error);
        }
        self.stream.read(buf)
    }
}
#[cfg(unix)]
impl Write for Channel {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
