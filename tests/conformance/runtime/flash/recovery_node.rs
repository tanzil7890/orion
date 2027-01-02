//! Private one-slot agent on the disposable Linux host. No database client.
#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("Linux KVM required");
}

#[cfg(target_os = "linux")]
fn main() {
    linux::run().expect("managed KVM node");
}

#[cfg(target_os = "linux")]
mod linux {
    use orion_domain::{RequestId, Scope};
    use orion_edge::{
        Binding, Output, Verifier,
        node::{Node as Routed, Sessions, Worker},
        remote,
    };
    use orion_errors::{Code, Result};
    use orion_node::{
        activation::Agent,
        flash::{Action, LiveRunner, LiveSessions},
    };
    use orion_placement::{Lease, Node};
    use orion_protocol::{Channel, activation::Signer, read_frame, write_frame};
    use rustix::net::sockopt::socket_peercred;
    use std::{
        fs,
        os::unix::{
            fs::{MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        path::Path,
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    struct Guest(LiveSessions);

    impl Worker for Guest {
        fn remaining_ms(&self, b: &Binding) -> Result<u64> {
            self.0
                .route_budget(b.scope, b.lease, &hex::encode(b.policy))
        }
        fn run(
            &self,
            b: &Binding,
            id: RequestId,
            component: String,
            limit: usize,
            timeout: u64,
        ) -> Result<Output> {
            let result = self.0.dispatch(
                b.scope,
                b.lease,
                id,
                Action::Exec { component, limit },
                timeout,
            )?;
            Ok(Output {
                stdout: result.stdout,
                stderr: result.stderr,
                exit_code: result.exit_code,
            })
        }
        fn cancel(&self, b: &Binding, id: RequestId) -> Result<()> {
            self.0.cancel(b.scope, b.lease, id)
        }
    }

    fn serve(
        stream: UnixStream,
        agent: &mut Agent<LiveRunner>,
        sessions: &LiveSessions,
        routed: &Routed<Guest>,
        scope: Scope,
    ) -> Result<()> {
        if socket_peercred(&stream)
            .map_err(|_| Code::Unauthenticated)?
            .uid
            .as_raw()
            != 60974
        {
            return Err(Code::Forbidden);
        }
        let mut channel = Channel::new(stream, Instant::now() + Duration::from_secs(5));
        match read_frame::<String>(&mut channel)
            .map_err(|_| Code::InvalidArgument)?
            .as_str()
        {
            "directory" => {
                let update = read_frame(&mut channel).map_err(|_| Code::InvalidArgument)?;
                write_frame(channel, &routed.apply(update)).map_err(|_| Code::Unavailable)
            }
            "reload" => {
                write_frame(channel, &routed.reload_replay()).map_err(|_| Code::Unavailable)
            }
            "stats" => {
                write_frame(channel, &routed.metrics.snapshot()).map_err(|_| Code::Unavailable)
            }
            "control" => agent.serve_once(channel, |_| sessions.ready()),
            "probe" => {
                // Only the dedicated controller may observe the counter and identity.
                // The probe cannot mutate authority, renew a lease or open broker paths.
                let (lease, component): (Lease, String) =
                    read_frame(&mut channel).map_err(|_| Code::InvalidArgument)?;
                if !matches!(component.as_str(), "increment" | "identity" | "read") {
                    return Err(Code::Forbidden);
                }
                let reply = sessions
                    .dispatch(
                        scope,
                        lease,
                        RequestId::generate(),
                        Action::Exec {
                            component,
                            limit: 64,
                        },
                        500,
                    )
                    .and_then(|output| {
                        if output.exit_code == 0 {
                            Ok(output.stdout)
                        } else {
                            Err(Code::Internal)
                        }
                    });
                write_frame(channel, &reply).map_err(|_| Code::Unavailable)
            }
            _ => Err(Code::InvalidArgument),
        }
    }

    fn replay() -> Result<Sessions> {
        // The supervisor owns the config directory and authorizes exactly
        // one initialization. Never recreate a missing or corrupt journal.
        let config = Path::new("/run/orion-flash-config");
        let key_path = config.join("replay.key");
        let meta = fs::symlink_metadata(&key_path).map_err(|_| Code::Unavailable)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.len() != 32
            || meta.uid() != orion_protocol::flash::NODE_UID
            || meta.mode() & 0o7777 != 0o400
        {
            return Err(Code::Forbidden);
        }
        let key = zeroize::Zeroizing::new(fs::read(key_path).map_err(|_| Code::Unavailable)?);
        let key = key
            .as_slice()
            .try_into()
            .map_err(|_| Code::InvalidArgument)?;
        let root = Path::new("/var/lib/orion-replay");
        if config
            .join("replay.initialize")
            .try_exists()
            .map_err(|_| Code::Unavailable)?
        {
            Sessions::initialize(root, key)
        } else {
            Sessions::recover(root, key)
        }
    }

    pub fn run() -> Result<()> {
        let (scope, node, controller, key): (Scope, Node, [u8; 32], Vec<u8>) =
            serde_json::from_slice(&fs::read("/run/orion-flash-config/agent.json").unwrap())
                .unwrap();
        let (expected, key_route): (orion_domain::NodeId, [u8; 32]) =
            serde_json::from_slice(&fs::read("/run/orion-flash-config/edge.json").unwrap())
                .unwrap();
        if expected != node.id {
            return Err(Code::Forbidden);
        }
        let (mut agent, sessions) = LiveRunner::bind(
            Path::new("/var/lib/orion-activation"),
            scope,
            node,
            controller,
            Signer::from_pkcs8(&key)?,
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while sessions.capacity() != 1 {
            if Instant::now() >= deadline {
                return Err(Code::Unavailable);
            }
            thread::sleep(Duration::from_millis(25));
        }
        let routed = Arc::new(Routed::with_sessions(
            expected,
            Verifier::new(1, key_route)?,
            "local".into(),
            Guest(sessions.clone()),
            replay()?,
        )?);
        let cleanup = Arc::downgrade(&routed);
        thread::Builder::new()
            .name("orion-replay".into())
            .spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(1));
                    let Some(node) = cleanup.upgrade() else {
                        return;
                    };
                    if node.sweep_replay().is_err() {
                        eprintln!("Replay storage unavailable");
                        return;
                    }
                }
            })
            .map_err(|_| Code::Unavailable)?;
        let _network = match std::env::var_os("ORION_QUALIFY_ROUTE_LISTEN") {
            Some(address) => {
                let address = address
                    .to_str()
                    .ok_or(Code::InvalidArgument)?
                    .parse()
                    .map_err(|_| Code::InvalidArgument)?;
                let identity =
                    remote::Identity::load(Path::new("/run/orion-flash-config/tls/node"))
                        .map_err(|_| Code::Forbidden)?;
                Some(
                    remote::serve_node(routed.clone(), address, identity)
                        .map_err(|_| Code::Unavailable)?,
                )
            }
            None => None,
        };
        orion_edge::transport::serve_node(routed.clone()).map_err(|_| Code::Unavailable)?;
        let socket = "/run/orion-managed/node.sock";
        let listener = UnixListener::bind(socket).unwrap();
        fs::set_permissions(socket, fs::Permissions::from_mode(0o660)).unwrap();
        for stream in listener.incoming() {
            if let Err(code) = serve(stream.unwrap(), &mut agent, &sessions, &routed, scope) {
                eprintln!("Node turn refused {code:?}");
            }
        }
        Err(Code::Unavailable)
    }
}
