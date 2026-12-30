//! Run `cargo test --locked --release -p orion-snapshot snapshot_restore_benchmark -- --ignored --nocapture`.
//! Each trial seals a new synthetic checkpoint. Time only the verified load,
//! including cache fill and sync on misses, authentication and decryption.
//! Setup, eviction, TCP connection, result comparison and teardown are outside
//! the timer. OS caches remain warm. Loopback is a transport proxy only.
//! There is no WAN, VM startup or one-use service activation in these samples.
use crate::{
    CheckpointContext, Lineage, RestoreCheck, SafePoint, VerifiedManifest, commit, fixture, restore,
};
use orion_artifacts::{Descriptor, Store, copy_verified};
use orion_cas::{Cas, Limits};
use orion_crypto::DevelopmentKeys;
use orion_domain::Scope;
use orion_errors::{Code, Result};
use ring::signature::KeyPair;
use std::{
    fs::Permissions,
    io::{self, Cursor, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);
const SAMPLES: usize = 101;

struct Loopback {
    scope: Scope,
    socket: TcpStream,
}

impl Store for Loopback {
    type Reader = Cursor<Vec<u8>>;
    fn scope(&self) -> Scope {
        self.scope
    }
    fn put(&self, _: &Descriptor, _: &mut dyn Read) -> Result<Self::Reader> {
        Err(Code::Forbidden)
    }
    fn get(&self, descriptor: &Descriptor) -> Result<Self::Reader> {
        let mut socket = &self.socket;
        socket.write_all(descriptor.digest().as_bytes()).unwrap();
        let mut bytes = Vec::with_capacity(descriptor.size() as usize);
        copy_verified(descriptor, &mut socket.take(descriptor.size()), &mut bytes)?;
        Ok(Cursor::new(bytes))
    }
}

// Close the listener before transmitting anything. Only the matched socket
// pair survives, for exactly three ordered, fixed-length digest requests.
fn pair(scope: Scope) -> (Loopback, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    let socket = TcpStream::connect_timeout(&listener.local_addr().unwrap(), TIMEOUT).unwrap();
    listener.set_nonblocking(true).unwrap();
    // On macOS the client can finish connecting before the server's accept
    // queue is ready. Bound both sides of the handshake outside the timer.
    let (peer, address) = loop {
        match listener.accept() {
            Ok(pair) => break pair,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                assert!(Instant::now() < deadline, "loopback accept timed out");
                thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("loopback accept failed: {e}"),
        }
    };
    assert_eq!(address, socket.local_addr().unwrap());
    for stream in [&socket, &peer] {
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        stream.set_nodelay(true).unwrap();
    }
    (Loopback { scope, socket }, peer)
}

fn sample(
    origin: &impl Store,
    cache: &Cas,
    receipt: &[u8],
    check: &mut RestoreCheck<'_>,
    expected: &[u8],
) -> u128 {
    check.deadline = Instant::now() + TIMEOUT;
    let start = Instant::now();
    let image = restore::load(origin, cache, receipt, check).unwrap();
    let elapsed = start.elapsed().as_nanos();
    assert!(image.as_slice() == expected);
    assert_eq!(cache.usage().unwrap().objects, 3);
    elapsed
}

#[test]
#[ignore = "manual release measurement of local and loopback checkpoint reads"]
fn snapshot_restore_benchmark() {
    let source = source();
    let destination = CheckpointContext {
        generation: source.generation.next().unwrap().next().unwrap(),
        ..source
    };
    let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
    let public_key = keys.signer().public_key().as_ref();
    let limits = Limits {
        max_bytes: 2 * 1024 * 1024,
        max_objects: 3,
        reserve_bytes: 0,
    };
    let image = vec![0x5a; 1536 * 1024];
    let workspace = b"synthetic workspace";
    let (mut hit, mut miss, mut tcp) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..SAMPLES {
        let root = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let origin = Cas::open_store(root.path(), source.scope, limits).unwrap();
        let cache = Cas::open(root.path(), source.scope, limits).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        let point = SafePoint::acquire(source, workspace.to_vec(), deadline).unwrap();
        let receipt = commit::prepare(&origin, point, image.clone(), &keys, keys.signer()).unwrap();
        let mut check = RestoreCheck {
            destination,
            workspace,
            keys: &keys,
            public_key,
            deadline,
        };
        assert_eq!(cache.evict_to(0).unwrap().objects, 0);
        miss.push(sample(&origin, &cache, &receipt, &mut check, &image));

        let reference: commit::Receipt = serde_json::from_slice(&receipt).unwrap();
        let mut bytes = Vec::new();
        origin
            .get(&reference.manifest)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let expected = destination.source(reference.snapshot_id).unwrap();
        let verified = VerifiedManifest::verify(&bytes, public_key, &expected).unwrap();
        let mut objects = vec![reference.manifest];
        objects.extend(verified.descriptors().copied());
        assert_eq!(objects.len(), 3);
        assert_eq!(cache.evict_to(0).unwrap().objects, 0);
        let (proxy, mut peer) = pair(source.scope);
        thread::scope(|threads| {
            threads.spawn(|| {
                for d in objects {
                    let mut digest = [0; 32];
                    peer.read_exact(&mut digest).unwrap();
                    assert_eq!(&digest, d.digest().as_bytes());
                    let mut pin = origin.get(&d).unwrap();
                    assert_eq!(io::copy(&mut pin, &mut peer).unwrap(), d.size());
                }
            });
            tcp.push(sample(&proxy, &cache, &receipt, &mut check, &image));
        });
        drop(peer);
        // The origin is now offline. A false cache hit fails the trial.
        hit.push(sample(&proxy, &cache, &receipt, &mut check, &image));
    }
    for (path, ns) in [("hit", hit), ("local_miss", miss), ("loopback_proxy", tcp)] {
        report(path, ns, image.len(), workspace.len());
    }
}

pub(super) fn report(path: &str, mut ns: Vec<u128>, memory_bytes: usize, workspace_bytes: usize) {
    ns.sort_unstable();
    let q = |p: usize| ns[(ns.len() * p).div_ceil(100) - 1];
    println!(
        "ORION_SNAPSHOT_NS {}",
        serde_json::json!({
            "path": path, "n": ns.len(), "memory_bytes": memory_bytes, "workspace_bytes": workspace_bytes,
            "min": ns[0], "mean": ns.iter().sum::<u128>() / ns.len() as u128, "median": q(50),
            "p95": q(95), "p99": q(99), "max": q(100),
        })
    );
}

fn source() -> CheckpointContext {
    let capture = fixture::capture();
    CheckpointContext {
        scope: capture.scope,
        sandbox_id: capture.sandbox_id,
        generation: capture.generation,
        fence: capture.fence,
        template_digest: capture.template_digest,
        policy_digest: capture.policy_digest,
        eligibility_digest: capture.eligibility_digest,
        cpu_compatibility_domain: capture.cpu_compatibility_domain,
    }
}

#[test]
#[ignore = "manual measurement with the broker's development profile"]
fn snapshot_publication_benchmark() {
    let source = source();
    let destination = CheckpointContext {
        generation: source.generation.next().unwrap().next().unwrap(),
        ..source
    };
    let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
    let image = vec![0x5a; 1536 * 1024];
    let workspace = b"synthetic workspace";
    let mut commits = Vec::new();
    let mut consumes = Vec::new();
    for _ in 0..31 {
        let root = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let mut owner = Lineage::open(root.path()).unwrap();
        let bytes = image.clone();
        let point =
            SafePoint::acquire(source, workspace.to_vec(), Instant::now() + TIMEOUT).unwrap();
        let start = Instant::now();
        owner
            .commit(point, bytes, &keys, keys.signer(), || Ok(()))
            .unwrap();
        commits.push(start.elapsed().as_nanos());
        drop(owner);
        let mut owner = Lineage::open(root.path()).unwrap();
        let check = RestoreCheck {
            destination,
            workspace,
            keys: &keys,
            public_key: keys.signer().public_key().as_ref(),
            deadline: Instant::now() + TIMEOUT,
        };
        let start = Instant::now();
        let restored = owner.restore(&check, || Ok(())).unwrap();
        consumes.push(start.elapsed().as_nanos());
        assert!(restored.as_slice() == image);
    }
    report("commit", commits, image.len(), workspace.len());
    report("consume", consumes, image.len(), workspace.len());
}
