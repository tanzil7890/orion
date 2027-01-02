//! Actual TLS sockets and signatures. The portable worker counts calls only.
//! The isolated Linux workflow separately exercises the pinned KVM worker.
#![cfg(unix)]
mod fixture;
use fixture::*;
use orion_domain::{NodeId, RequestId};
use orion_edge::{
    Binding, Frame, Input, Output, Request,
    metrics::Metrics,
    node::{Node, Worker},
    proxy::{Backend, Gateway},
    remote::{Identity, Remote, serve_node},
};
use orion_errors::{Code, Result};
use orion_exec::stream::Event;
use std::{
    fs,
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn credentials() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/integration/edge-node/remote_certs.py");
    assert!(
        Command::new("python3")
            .arg("-I")
            .arg(script)
            .arg(dir.path())
            .status()
            .unwrap()
            .success()
    );
    dir
}
fn identity(dir: &TempDir, who: &str) -> Identity {
    Identity::load(&dir.path().join(who)).unwrap()
}
fn address() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}
struct WorkerProbe {
    calls: Arc<AtomicUsize>,
    gate: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
}
impl Worker for WorkerProbe {
    fn remaining_ms(&self, _: &Binding) -> Result<u64> {
        Ok(5000)
    }
    fn run(
        &self,
        _: &Binding,
        _: RequestId,
        component: String,
        _: usize,
        _: u64,
    ) -> Result<Output> {
        assert_eq!(component, "increment");
        let count = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((entered, go)) = &self.gate {
            entered.send(()).unwrap();
            go.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
        }
        Ok(Output {
            stdout: count.to_string(),
            stderr: String::new(),
            exit_code: 0,
        })
    }
    fn cancel(&self, _: &Binding, _: RequestId) -> Result<()> {
        panic!("unexpected cancellation")
    }
}

#[test]
fn mutual_tls_pools_only_authenticated_channels_and_rechecks_current_authority() -> Result<()> {
    let dir = credentials();
    let route = binding();
    let issuer = signer();
    let calls = Arc::new(AtomicUsize::new(0));
    let node = Arc::new(Node::new(
        route.lease.node,
        keys(&issuer),
        "local".into(),
        WorkerProbe {
            calls: calls.clone(),
            gate: None,
        },
    )?);
    node.apply(update(&issuer, &route, false))?;
    let server = serve_node(node.clone(), address(), identity(&dir, "node")).unwrap();
    let remote = Remote::new(
        route.lease.node,
        server.local_addr(),
        identity(&dir, "edge"),
    )
    .unwrap();
    let other = Binding {
        lease: orion_placement::Lease {
            node: NodeId::generate(),
            ..route.lease
        },
        ..route.clone()
    };
    assert_eq!(
        remote.lookup(&other, &Metrics::default()),
        Err(Code::StaleFence)
    );
    let now = orion_edge::auth::now_ms()?;
    let other = issuer.issue(&route, "other", now, now + 10_000)?;
    let expired = issuer.issue(&route, SUBJECT, 1, 2)?;
    let metrics = Metrics::default();
    assert_eq!(
        remote.forward(&route, start(&other, 64), &metrics),
        Err(Code::Forbidden)
    );
    assert_eq!(
        remote.forward(&route, start(&expired, 64), &metrics),
        Err(Code::DeadlineExceeded)
    );
    assert_eq!(metrics.snapshot().connections, 1);
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let edge = Gateway::new(keys(&issuer), "local".into(), remote)?;
    let grant = token(&issuer, &route);
    for expected in ["1", "2"] {
        let batch = edge.handle(SUBJECT, start(&grant, 64))?;
        assert!(matches!(&batch.frames[1].event, Event::Stdout { data } if data == expected));
    }
    let snap = edge.metrics.snapshot();
    assert_eq!((snap.misses, snap.connections, snap.reuses), (1, 0, 3));
    node.apply(update(&issuer, &route, true))?;
    assert_eq!(
        edge.handle(SUBJECT, start(&grant, 64)),
        Err(Code::Forbidden)
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn both_directions_require_a_trusted_chain_and_the_exact_pinned_leaf() -> Result<()> {
    let dir = credentials();
    let foreign = credentials();
    let issuer = signer();
    let route = binding();
    let calls = Arc::new(AtomicUsize::new(0));
    let node = Arc::new(Node::new(
        route.lease.node,
        keys(&issuer),
        "local".into(),
        WorkerProbe {
            calls: calls.clone(),
            gate: None,
        },
    )?);
    node.apply(update(&issuer, &route, false))?;
    for role in ["edge", "node"] {
        for file in ["ca.der", "peer.der"] {
            let target = dir.path().join(role).join(file);
            let original = fs::read(&target).unwrap();
            fs::copy(foreign.path().join(role).join(file), &target).unwrap();
            let server = serve_node(node.clone(), address(), identity(&dir, "node")).unwrap();
            let remote = Remote::new(
                route.lease.node,
                server.local_addr(),
                identity(&dir, "edge"),
            )
            .unwrap();
            let metrics = Metrics::default();
            assert_eq!(
                remote.forward(&route, start(&token(&issuer, &route), 64), &metrics),
                Err(Code::Unavailable),
                "{role} {file}"
            );
            assert_eq!(metrics.snapshot().connections, 0);
            fs::write(target, original).unwrap();
        }
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert_eq!(node.metrics.snapshot().auth.iter().sum::<u64>(), 0);
    Ok(())
}

#[test]
fn no_cleartext_or_unauthenticated_client_and_no_reuse_after_shutdown() -> Result<()> {
    use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
    use std::io::{Read, Write};
    let dir = credentials();
    let issuer = signer();
    let route = binding();
    let node = Arc::new(Node::new(
        route.lease.node,
        keys(&issuer),
        "local".into(),
        WorkerProbe {
            calls: Default::default(),
            gate: None,
        },
    )?);
    node.apply(update(&issuer, &route, false))?;
    let server = serve_node(node.clone(), address(), identity(&dir, "node")).unwrap();
    let connect = || {
        let s = TcpStream::connect_timeout(&server.local_addr(), Duration::from_secs(1)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        s
    };
    let mut plain = connect();
    plain.write_all(b"no plain text").unwrap();
    let mut bytes = [0_u8; 20];
    let n = plain.read(&mut bytes).unwrap_or(0);
    assert!(n == 0 || bytes[0] == 21); // TLS alert or closure
    let mut roots = RootCertStore::empty();
    roots
        .add(fs::read(dir.path().join("edge/ca.der")).unwrap().into())
        .unwrap();
    #[expect(
        deprecated,
        reason = "Use the same ring provider as the private test endpoint"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let make = |authenticated: bool, alpn: &[u8]| {
        let builder = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots.clone());
        let mut cfg = if authenticated {
            let cert = fs::read(dir.path().join("edge/cert.der")).unwrap();
            let key = fs::read(dir.path().join("edge/key.der")).unwrap();
            builder
                .with_client_auth_cert(
                    vec![cert.into()],
                    rustls::pki_types::PrivatePkcs8KeyDer::from(key).into(),
                )
                .unwrap()
        } else {
            builder.with_no_client_auth()
        };
        if !alpn.is_empty() {
            cfg.alpn_protocols = vec![alpn.to_vec()];
        }
        let conn = ClientConnection::new(Arc::new(cfg), "orion-node.internal".try_into().unwrap())
            .unwrap();
        StreamOwned::new(conn, connect())
    };
    for mut client in [
        make(false, b"orion.route.v1"),
        make(true, b"orion.unknown"),
        make(true, b""),
    ] {
        assert!(client.read_exact(&mut [0u8]).is_err());
    }

    // Even a pinned peer cannot bypass the workspace frame allocation cap.
    let mut client = make(true, b"orion.route.v1");
    let mut ready = [0; 20];
    client.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"orion.route.v1 ready");
    client.write_all(&8193u32.to_be_bytes()).unwrap();
    client.flush().unwrap();
    assert!(client.read_exact(&mut [0u8]).is_err());
    let remote = Remote::new(
        route.lease.node,
        server.local_addr(),
        identity(&dir, "edge"),
    )
    .unwrap();
    let metrics = Metrics::default();
    remote.lookup(&route, &metrics)?;
    let stopping = Instant::now();
    drop(server);
    // The peer deliberately holds its idle session open. Shutdown must
    // interrupt the read well before the five-second idle deadline.
    assert!(stopping.elapsed() < Duration::from_secs(1));
    assert!(remote.lookup(&route, &metrics).is_err());
    assert_eq!(metrics.snapshot().connections, 1);
    assert_eq!(node.metrics.snapshot().auth.iter().sum::<u64>(), 0);
    Ok(())
}

#[test]
fn only_private_operator_endpoints_and_restricted_regular_identity_files() -> Result<()> {
    let dir = credentials();
    let issuer = signer();
    let route = binding();
    let node = Arc::new(Node::new(
        route.lease.node,
        keys(&issuer),
        "local".into(),
        WorkerProbe {
            calls: Default::default(),
            gate: None,
        },
    )?);
    for endpoint in [
        "0.0.0.0:1",
        "[::]:1",
        "[::ffff:127.0.0.1]:1",
        "203.0.113.7:1",
        "169.254.169.254:1",
        "224.0.0.1:1",
    ] {
        let addr = endpoint.parse().unwrap();
        assert!(Remote::new(route.lease.node, addr, identity(&dir, "edge")).is_err());
        assert!(serve_node(node.clone(), addr, identity(&dir, "node")).is_err());
    }
    assert!(Remote::new(route.lease.node, address(), identity(&dir, "edge")).is_err());
    assert!(
        Remote::new(
            route.lease.node,
            "10.77.0.1:8443".parse().unwrap(),
            identity(&dir, "edge")
        )
        .is_ok()
    );
    let path = dir.path().join("edge");
    let key = path.join("key.der");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Identity::load(&path).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&key, path.join("old")).unwrap();
    symlink("old", &key).unwrap();
    assert!(Identity::load(&path).is_err());
    fs::remove_file(&key).unwrap();
    fs::hard_link(path.join("old"), &key).unwrap();
    assert!(Identity::load(&path).is_err());
    fs::remove_file(&key).unwrap();
    fs::write(&key, [0u8; 8193]).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Identity::load(&path).is_err());
    Ok(())
}

#[test]
fn a_stalled_handshake_cannot_occupy_a_slot_indefinitely() {
    let dir = credentials();
    let silent = TcpListener::bind(address()).unwrap();
    let route = binding();
    let remote = Remote::new(
        route.lease.node,
        silent.local_addr().unwrap(),
        identity(&dir, "edge"),
    )
    .unwrap();
    let start = Instant::now();
    assert_eq!(
        remote.lookup(&route, &Metrics::default()),
        Err(Code::Unavailable)
    );
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn lost_authenticated_reply_reports_uncertainty_and_resume_never_reexecutes() -> Result<()> {
    let dir = credentials();
    let route = binding();
    let issuer = signer();
    let calls = Arc::new(AtomicUsize::new(0));
    let (entered, wait) = mpsc::channel();
    let (go, signal) = mpsc::channel();
    let node = Arc::new(Node::new(
        route.lease.node,
        keys(&issuer),
        "local".into(),
        WorkerProbe {
            calls: calls.clone(),
            gate: Some((entered, Mutex::new(signal))),
        },
    )?);
    node.apply(update(&issuer, &route, false))?;
    let server = serve_node(node.clone(), address(), identity(&dir, "node")).unwrap();
    let remote = Remote::new(
        route.lease.node,
        server.local_addr(),
        identity(&dir, "edge"),
    )
    .unwrap();
    let grant = token(&issuer, &route);
    let mut request = start(&grant, 64);
    if let Input::Start { timeout_ms, .. } = &mut request.frame.event {
        *timeout_ms = 3000;
    }
    let resume = Request {
        token: grant,
        frame: Frame {
            event: Input::Resume { window: 64 },
            sequence: 2,
            ..request.frame.clone()
        },
    };
    let b = route.clone();
    let attempt = std::thread::spawn(move || remote.forward(&b, request, &Metrics::default()));
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    let shutdown = std::thread::spawn(move || drop(server));
    let interrupted = attempt.join().unwrap();
    go.send(()).unwrap();
    shutdown.join().unwrap();
    assert_eq!(interrupted, Err(Code::OutcomeUnknown));
    let replacement = serve_node(node, address(), identity(&dir, "node")).unwrap();
    let new = Remote::new(
        route.lease.node,
        replacement.local_addr(),
        identity(&dir, "edge"),
    )
    .unwrap();
    let batch = new.forward(&route, resume, &Metrics::default())?;
    assert!(matches!(&batch.frames[1].event, Event::Stdout { data } if data == "1"));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}
