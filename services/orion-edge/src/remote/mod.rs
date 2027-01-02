//! Private development transport for a single operator-enrolled node.
//! No route or client input can choose a service address or switch transports.
mod identity;
mod server;

pub use identity::Identity;
pub use server::{Server, serve_edge, serve_node};

use crate::{
    Batch, Binding, Request,
    metrics::Metrics,
    proxy::{Backend, CALL},
    wire::{Hop, Reply},
};
use orion_domain::NodeId;
use orion_errors::{Code, Result};
use orion_protocol::{read_frame, write_frame};
use rustix::net::{RecvFlags, recv};
use rustls::{ClientConfig, ClientConnection, StreamOwned, pki_types::CertificateDer};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

const CONNECTIONS: usize = 4;
const HANDSHAKE: Duration = Duration::from_secs(1);
const IDLE: Duration = Duration::from_secs(5);
const LIFETIME: Duration = Duration::from_secs(15);
// A TLS 1.3 client can finish before the server accepts its certificate.
// Require an authenticated confirmation of the node's pin check as well.
const READY: &[u8] = identity::ROUTE.ready;

fn private(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.is_private() || v4.is_loopback())
}

/// Set timeouts on every underlying I/O, including rustls's internal reads.
/// A trickle of partial bytes cannot extend the handshake or frame deadline.
struct Timed {
    socket: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut.into())
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

struct Connection {
    stream: StreamOwned<ClientConnection, Timed>,
    renew_at: Instant,
    idle_since: Instant,
}

impl Connection {
    fn reusable(&self) -> bool {
        if Instant::now() + CALL >= self.renew_at || self.idle_since.elapsed() >= IDLE - HANDSHAKE {
            return false;
        }
        // Never reuse after EOF or unsolicited bytes. Only this slot owns the socket.
        matches!(
            recv(
                &self.stream.sock.socket,
                &mut [0u8][..],
                RecvFlags::PEEK | RecvFlags::DONTWAIT
            ),
            Err(rustix::io::Errno::AGAIN)
        )
    }
}

pub struct Remote {
    node: NodeId,
    address: SocketAddr,
    config: Arc<ClientConfig>,
    peer: CertificateDer<'static>,
    pool: [Mutex<Option<Connection>>; CONNECTIONS],
}

impl Remote {
    pub fn new(node: NodeId, address: SocketAddr, identity: Identity) -> io::Result<Self> {
        if !private(address.ip()) || address.port() == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (config, peer) = identity.client()?;
        Ok(Self {
            node,
            address,
            config,
            peer,
            pool: Default::default(),
        })
    }

    fn connect(&self, until: Instant) -> io::Result<Connection> {
        let start = Instant::now();
        let deadline = until.min(start + HANDSHAKE);
        let timeout = deadline
            .checked_duration_since(start)
            .filter(|duration| !duration.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        let socket = TcpStream::connect_timeout(&self.address, timeout)?;
        socket.set_nodelay(true)?;
        let mut io = Timed { socket, deadline };
        let mut conn = ClientConnection::new(
            self.config.clone(),
            identity::ROUTE
                .server
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidInput)?,
        )
        .map_err(|_| io::ErrorKind::InvalidData)?;
        conn.complete_io(&mut io)?;
        identity::pinned(&conn, &self.peer, identity::ROUTE)?;
        let mut stream = StreamOwned::new(conn, io);
        let mut ready = [0u8; READY.len()];
        stream.read_exact(&mut ready)?;
        if ready != READY {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Connection {
            stream,
            renew_at: start + LIFETIME,
            idle_since: Instant::now(),
        })
    }

    fn call(&self, b: &Binding, request: Hop, metrics: &Metrics, until: Instant) -> Result<Reply> {
        if b.lease.node != self.node {
            return Err(Code::StaleFence);
        }
        let deadline = until.min(Instant::now() + CALL);
        let mut slot = self
            .pool
            .iter()
            .find_map(|v| v.try_lock().ok())
            .ok_or(Code::ResourceExhausted)?;
        let mut channel = match slot.take().filter(Connection::reusable) {
            Some(existing) => {
                metrics.reuses.fetch_add(1, Ordering::Relaxed);
                existing
            }
            None => {
                let new = self.connect(deadline).map_err(|_| Code::Unavailable)?;
                metrics.connections.fetch_add(1, Ordering::Relaxed);
                new
            }
        };
        if Instant::now() >= deadline {
            return Err(Code::DeadlineExceeded);
        }
        channel.stream.sock.deadline = deadline;
        // No retry or downgrade on a partial send, timeout or malformed reply.
        // Drop the entire TLS session. Only the caller can decide to resume.
        write_frame(&mut channel.stream, &request).map_err(|_| Code::OutcomeUnknown)?;
        let reply = read_frame::<Reply>(&mut channel.stream).map_err(|_| Code::OutcomeUnknown)?;
        channel
            .stream
            .sock
            .remaining()
            .map_err(|_| Code::OutcomeUnknown)?;
        match (&request, &reply) {
            (Hop::Lookup(_), Reply::Record(_)) | (Hop::Exec(_), Reply::Frames(Err(_))) => {}
            (Hop::Exec(req), Reply::Frames(Ok(batch)))
                if batch.exec_id == req.frame.exec_id && batch.version == 1 => {}
            _ => return Err(Code::OutcomeUnknown),
        }
        channel.idle_since = Instant::now();
        *slot = Some(channel);
        Ok(reply)
    }
}

impl Backend for Remote {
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
