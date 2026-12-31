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
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    fn serve(
        stream: UnixStream,
        agent: &mut Agent<LiveRunner>,
        sessions: &LiveSessions,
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

    pub fn run() -> Result<()> {
        let (scope, node, controller, key): (Scope, Node, [u8; 32], Vec<u8>) =
            serde_json::from_slice(&fs::read("/run/orion-flash-config/agent.json").unwrap())
                .unwrap();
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
        let socket = "/run/orion-managed/node.sock";
        let listener = UnixListener::bind(socket).unwrap();
        fs::set_permissions(socket, fs::Permissions::from_mode(0o660)).unwrap();
        for stream in listener.incoming() {
            if let Err(code) = serve(stream.unwrap(), &mut agent, &sessions, scope) {
                eprintln!("Node turn refused {code:?}");
            }
        }
        Err(Code::Unavailable)
    }
}
