//! Bounded, mutually authenticated listeners for two disjoint TLS profiles.
use super::{CALL, CONNECTIONS, HANDSHAKE, IDLE, LIFETIME, Timed, identity, private};
use crate::{
    client::client_reply,
    node::{Node, Worker},
    proxy::{Backend, Gateway},
    wire::{Hop, PRINCIPAL, Reply},
};
use orion_errors::Code;
use orion_protocol::{read_frame, write_frame};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::CertificateDer};
use std::{
    io::{self, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct Slot {
    socket: Mutex<Option<TcpStream>>,
    closing: AtomicBool,
}

/// Retain this handle for the lifetime of the service. Dropping it closes
/// the listener, interrupts idle TLS reads and waits for bounded worker calls.
#[must_use]
pub struct Server {
    address: SocketAddr,
    workers: Vec<(Arc<Slot>, JoinHandle<()>)>,
}
impl Server {
    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        for (slot, thread) in &self.workers {
            slot.closing.store(true, Ordering::Release);
            if let Ok(active) = slot.socket.lock()
                && let Some(socket) = active.as_ref()
            {
                let _ = socket.shutdown(Shutdown::Both);
            }
            thread.thread().unpark();
        }
        for (_, thread) in self.workers.drain(..) {
            let _ = thread.join();
        }
    }
}

type Channel = StreamOwned<ServerConnection, Timed>;

/// The listener's role determines both its identity policy and the complete
/// wire vocabulary. An authenticated peer cannot select a protocol handler.
trait Service {
    const PROFILE: identity::Profile;
    fn exchange(
        &self,
        stream: &mut Channel,
        closing: &AtomicBool,
        start: Instant,
    ) -> io::Result<()>;
}

impl<W: Worker> Service for Node<W> {
    const PROFILE: identity::Profile = identity::ROUTE;

    fn exchange(
        &self,
        stream: &mut Channel,
        closing: &AtomicBool,
        start: Instant,
    ) -> io::Result<()> {
        let expires = start + LIFETIME;
        loop {
            stream.sock.deadline = expires.min(Instant::now() + IDLE);
            let request = read_frame::<Hop>(&mut *stream)?;
            stream.sock.remaining()?;
            if closing.load(Ordering::Acquire) {
                return Ok(());
            }
            stream.sock.deadline = expires.min(Instant::now() + CALL);
            let response = match request {
                Hop::Lookup(b) => Reply::Record(self.lookup(&b)),
                Hop::Exec(req) => Reply::Frames(self.handle(PRINCIPAL, req)),
            };
            write_frame(&mut *stream, &response)?;
        }
    }
}

impl<B: Backend> Service for Gateway<B> {
    const PROFILE: identity::Profile = identity::EXEC;

    fn exchange(&self, stream: &mut Channel, closing: &AtomicBool, _: Instant) -> io::Result<()> {
        // Exactly one exec frame. No admin commands and no node lookup RPCs.
        // The pinned ingress client represents the single enrolled principal.
        let ready = Instant::now();
        stream.sock.deadline = ready + Duration::from_secs(1);
        let request = read_frame(&mut *stream).map_err(|_| Code::InvalidArgument);
        stream.sock.remaining()?;
        if closing.load(Ordering::Acquire) {
            return Ok(());
        }
        stream.sock.deadline = ready + Duration::from_secs(4);
        let response = client_reply(self, request, stream.sock.deadline);
        write_frame(&mut *stream, &response)?;
        stream.conn.send_close_notify();
        stream.flush()
    }
}

struct Endpoint<S> {
    listener: TcpListener,
    service: Arc<S>,
    config: Arc<ServerConfig>,
    peer: CertificateDer<'static>,
}

impl<S: Service> Endpoint<S> {
    fn serve(&self, socket: TcpStream, closing: &AtomicBool) -> io::Result<()> {
        let start = Instant::now();
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        let mut io = Timed {
            socket,
            deadline: start + HANDSHAKE,
        };
        let mut conn =
            ServerConnection::new(self.config.clone()).map_err(|_| io::ErrorKind::InvalidData)?;
        conn.complete_io(&mut io)?;
        identity::pinned(&conn, &self.peer, S::PROFILE)?;
        if conn.server_name() != Some(S::PROFILE.server) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut stream = StreamOwned::new(conn, io);
        stream.write_all(S::PROFILE.ready)?;
        stream.flush()?;
        self.service.exchange(&mut stream, closing, start)
    }

    fn accept(&self, slot: &Slot) {
        // Wait for a connection without adding sleep latency to a cold miss.
        // The timeout bounds idle shutdown. Keep accept nonblocking because
        // another thread may have drained the queue after the readiness event.
        let mut fd = [PollFd::new(&self.listener, PollFlags::IN)];
        let wait = Timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        while !slot.closing.load(Ordering::Acquire) {
            match poll(&mut fd, Some(&wait)) {
                Ok(0) => continue,
                Ok(_) if fd[0].revents().contains(PollFlags::IN) => {}
                Err(rustix::io::Errno::INTR) => continue,
                _ => {
                    thread::park_timeout(Duration::from_millis(50));
                    continue;
                }
            }
            let (socket, peer) = match self.listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => {
                    thread::park_timeout(Duration::from_millis(50));
                    continue;
                }
            };
            if !private(peer.ip()) {
                continue;
            }
            let Ok(waker) = socket.try_clone() else {
                continue;
            };
            let Ok(mut guard) = slot.socket.lock() else {
                break;
            };
            if slot.closing.load(Ordering::Acquire) {
                break;
            }
            *guard = Some(waker);
            drop(guard);
            let _ = self.serve(socket, &slot.closing);
            let Ok(mut guard) = slot.socket.lock() else {
                break;
            };
            *guard = None;
        }
    }
}

/// Bind only an explicit private or loopback IPv4 address. Network-level
/// allowlists are still required at deployment. Authentication is mandatory.
pub fn serve_node<W: Worker + Send + Sync + 'static>(
    node: Arc<Node<W>>,
    address: SocketAddr,
    identity: identity::Identity,
) -> io::Result<Server> {
    listen(node, address, identity)
}

/// One authenticated exec request per connection, for the private client
/// only. Admin and directory traffic remain on their existing channels.
pub fn serve_edge<B: Backend + Send + Sync + 'static>(
    edge: Arc<Gateway<B>>,
    address: SocketAddr,
    identity: identity::Identity,
) -> io::Result<Server> {
    listen(edge, address, identity)
}

fn listen<S: Service + Send + Sync + 'static>(
    service: Arc<S>,
    address: SocketAddr,
    identity: identity::Identity,
) -> io::Result<Server> {
    if !private(address.ip()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (config, peer) = identity.server(S::PROFILE)?;
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    let mut server = Server {
        address: listener.local_addr()?,
        workers: Vec::with_capacity(CONNECTIONS),
    };
    let endpoint = Arc::new(Endpoint {
        listener,
        service,
        config,
        peer,
    });
    for _ in 0..CONNECTIONS {
        let slot = Arc::new(Slot {
            socket: Mutex::new(None),
            closing: AtomicBool::new(false),
        });
        let worker = slot.clone();
        let service = endpoint.clone();
        let thread = thread::Builder::new()
            .name("orion-mtls".into())
            .spawn(move || service.accept(&worker))?;
        server.workers.push((slot, thread));
    }
    Ok(server)
}
