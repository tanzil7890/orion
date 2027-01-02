//! Fixed-size node listener for the private TLS profile.
use super::{CALL, CONNECTIONS, HANDSHAKE, IDLE, LIFETIME, READY, Timed, identity, private};
use crate::{
    node::{Node, Worker},
    wire::{Hop, PRINCIPAL, Reply},
};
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

struct Endpoint<W> {
    listener: TcpListener,
    node: Arc<Node<W>>,
    config: Arc<ServerConfig>,
    peer: CertificateDer<'static>,
}

impl<W: Worker> Endpoint<W> {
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
        identity::pinned(&conn, &self.peer)?;
        let mut stream = StreamOwned::new(conn, io);
        stream.write_all(READY)?;
        stream.flush()?;
        let expires = start + LIFETIME;
        loop {
            stream.sock.deadline = expires.min(Instant::now() + IDLE);
            let request = read_frame::<Hop>(&mut stream)?;
            stream.sock.remaining()?;
            if closing.load(Ordering::Acquire) {
                return Ok(());
            }
            stream.sock.deadline = expires.min(Instant::now() + CALL);
            let response = match request {
                Hop::Lookup(b) => Reply::Record(self.node.lookup(&b)),
                Hop::Exec(req) => Reply::Frames(self.node.handle(PRINCIPAL, req)),
            };
            write_frame(&mut stream, &response)?;
        }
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
    if !private(address.ip()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (config, peer) = identity.server()?;
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    let mut server = Server {
        address: listener.local_addr()?,
        workers: Vec::with_capacity(CONNECTIONS),
    };
    let endpoint = Arc::new(Endpoint {
        listener,
        node,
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
