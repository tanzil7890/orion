//! The private, same-host Linux profile pins both peer UIDs and paths.
//! A client cannot choose a network address or send a directory message.
pub mod exec;
use crate::wire::{Hop, PRINCIPAL, Reply};
use crate::{
    Batch, Binding, Request,
    metrics::Metrics,
    node::{Node, Worker},
    proxy::{Backend, CALL},
};
use orion_domain::NodeId;
use orion_errors::{Code, Result};
use orion_protocol::{Channel, read_frame, write_frame};
use rustix::net::{
    AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with,
    sockopt::socket_peercred,
};
use std::{
    fs, io,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/orion-route/node.sock";
const EDGE: u32 = 60976;
const NODE: u32 = orion_protocol::flash::NODE_UID;
const CLIENT: u32 = 60977;
const CONTROLLER: u32 = 60974;
const CONNECTIONS: usize = 4;

fn listener(path: &str) -> io::Result<UnixListener> {
    let socket = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(socket)
}

fn check(stream: &UnixStream, expected: u32) -> io::Result<()> {
    if socket_peercred(stream)?.uid.as_raw() != expected {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Exactly one bounded request at a time on each connection. The operating
/// system handles the listen backlog. Never spawn a thread per request.
fn accept(listener: &UnixListener, uid: u32, mut handle: impl FnMut(UnixStream) -> io::Result<()>) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) if check(&stream, uid).is_ok() => {
                let _ = handle(stream);
            }
            Ok(_) => {}
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

pub fn serve_node<W: Worker + Send + Sync + 'static>(node: Arc<Node<W>>) -> io::Result<()> {
    let server = listener(SOCKET)?;
    for _ in 0..CONNECTIONS {
        let node = node.clone();
        let socket = server.try_clone()?;
        thread::Builder::new()
            .name("orion-route".into())
            .spawn(move || {
                accept(&socket, EDGE, |s| {
                    let mut channel = Channel::new(s, Instant::now() + Duration::from_secs(5));
                    loop {
                        let request = read_frame::<Hop>(&mut channel)?;
                        channel.until(Instant::now() + Duration::from_millis(3500));
                        let reply = match request {
                            Hop::Lookup(binding) => Reply::Record(node.lookup(&binding)),
                            Hop::Exec(request) => Reply::Frames(node.handle(PRINCIPAL, request)),
                        };
                        write_frame(&mut channel, &reply)?;
                        channel.until(Instant::now() + Duration::from_secs(5));
                    }
                });
            })?;
    }
    Ok(())
}

struct Pool {
    node: NodeId,
    channels: [Mutex<Option<(UnixStream, Instant)>>; CONNECTIONS],
}

impl Pool {
    fn connect() -> io::Result<UnixStream> {
        // A full listen queue must not block an edge thread indefinitely.
        let fd = socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
            None,
        )?;
        connect(&fd, &SocketAddrUnix::new(SOCKET)?)?;
        let stream = UnixStream::from(fd);
        check(&stream, NODE)?;
        stream.set_nonblocking(false)?;
        Ok(stream)
    }
    fn call(&self, b: &Binding, request: Hop, metrics: &Metrics, until: Instant) -> Result<Reply> {
        if self.node != b.lease.node {
            return Err(Code::StaleFence);
        }
        let mut slot = self
            .channels
            .iter()
            .find_map(|m| m.try_lock().ok())
            .ok_or(Code::ResourceExhausted)?;
        let stream = if let Some((stream, at)) = slot.take()
            && at.elapsed() < Duration::from_secs(4)
            && orion_protocol::flash::idle(&stream)
            && check(&stream, NODE).is_ok()
        {
            metrics.reuses.fetch_add(1, Ordering::Relaxed);
            stream
        } else {
            let s = Self::connect().map_err(|_| Code::Unavailable)?;
            metrics.connections.fetch_add(1, Ordering::Relaxed);
            s
        };
        if Instant::now() >= until {
            return Err(Code::DeadlineExceeded);
        }
        let mut channel = Channel::new(
            stream.try_clone().map_err(|_| Code::Unavailable)?,
            until.min(Instant::now() + CALL),
        );
        // On any uncertain write or reply discard this connection. Only a
        // caller-provided resume cursor may recover an interrupted call.
        write_frame(&mut channel, &request).map_err(|_| Code::OutcomeUnknown)?;
        let reply = read_frame(channel).map_err(|_| Code::OutcomeUnknown)?;
        *slot = Some((stream, Instant::now()));
        Ok(reply)
    }
}

impl Backend for Pool {
    fn lookup(&self, b: &Binding, metrics: &Metrics) -> Result<String> {
        self.lookup_until(b, metrics, Instant::now() + CALL)
    }
    fn lookup_until(&self, b: &Binding, metrics: &Metrics, until: Instant) -> Result<String> {
        match self.call(b, Hop::Lookup(b.clone()), metrics, until)? {
            Reply::Record(result) => result,
            _ => Err(Code::OutcomeUnknown),
        }
    }
    fn forward(&self, b: &Binding, request: Request, metrics: &Metrics) -> Result<Batch> {
        self.forward_until(b, request, metrics, Instant::now() + CALL)
    }
    fn forward_until(
        &self,
        b: &Binding,
        request: Request,
        metrics: &Metrics,
        until: Instant,
    ) -> Result<Batch> {
        match self.call(b, Hop::Exec(request), metrics, until)? {
            Reply::Frames(result) => result,
            _ => Err(Code::OutcomeUnknown),
        }
    }
}
