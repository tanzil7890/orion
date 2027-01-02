//! Separate control and client sockets. Only the controller may push
//! directory records, read aggregate metrics or drain a replica.
use super::*;
use crate::client::client_reply;
use crate::{Verifier, proxy::Gateway};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Admin {
    Push { update: String },
    Drain { grace_ms: u64 },
    Stats {},
}

fn serve_client(stream: UnixStream, edge: &Gateway<impl Backend>) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(4);
    let mut channel = Channel::new(stream, until);
    let request = read_frame(&mut channel).map_err(|_| Code::InvalidArgument);
    write_frame(channel, &client_reply(edge, request, until))
}

fn serve_admin(stream: UnixStream, edge: &Gateway<impl Backend>) -> io::Result<()> {
    let mut channel = Channel::new(stream, Instant::now() + Duration::from_secs(2));
    // Multiple ordered updates per authenticated stream. Acknowledge each
    // only after it becomes visible. A broken stream never refreshes a TTL.
    for _ in 0..256 {
        let result = match read_frame::<Admin>(&mut channel)? {
            Admin::Push { update } => edge.apply(update),
            Admin::Drain { grace_ms } => edge.drain(grace_ms),
            Admin::Stats {} => Ok(()),
        };
        let ack = result.map(|()| edge.metrics.snapshot());
        write_frame(&mut channel, &ack)?;
        channel.until(Instant::now() + Duration::from_secs(2));
    }
    Ok(())
}

#[cfg(feature = "dev-edge")]
pub fn serve() -> io::Result<()> {
    if rustix::process::geteuid().as_raw() != EDGE {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let (node, key): (NodeId, [u8; 32]) =
        serde_json::from_slice(&fs::read("/run/orion-flash-config/edge.json")?)?;
    let keys = Verifier::new(1, key).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next(), args.next()) {
        (Some("qualify"), None, None) => listen(
            keys,
            None,
            Pool {
                node,
                channels: Default::default(),
            },
        ),
        #[cfg(feature = "dev-remote")]
        (Some("qualify-remote"), Some(peer), ingress) if args.next().is_none() => {
            use crate::remote::{Identity, Remote};
            let peer = peer.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
            let identity =
                Identity::load(std::path::Path::new("/run/orion-flash-config/tls/edge"))?;
            let ingress = ingress
                .map(|s| s.parse().map_err(|_| io::ErrorKind::InvalidInput))
                .transpose()?;
            listen(keys, ingress, Remote::new(node, peer, identity)?)
        }
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

fn listen(
    keys: Verifier,
    ingress: Option<std::net::SocketAddr>,
    pool: impl Backend + Send + Sync + 'static,
) -> io::Result<()> {
    let edge =
        Arc::new(Gateway::new(keys, "local".into(), pool).map_err(|_| io::ErrorKind::InvalidData)?);
    #[cfg(feature = "dev-remote")]
    let _ingress = if let Some(address) = ingress {
        let identity = crate::remote::Identity::load(std::path::Path::new(
            "/run/orion-flash-config/tls/ingress",
        ))?;
        Some(crate::remote::serve_edge(edge.clone(), address, identity)?)
    } else {
        None
    };
    #[cfg(not(feature = "dev-remote"))]
    if ingress.is_some() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let admin = listener("/run/orion-edge-admin/control.sock")?;
    let controller = edge.clone();
    thread::Builder::new()
        .name("orion-directory".into())
        .spawn(move || accept(&admin, CONTROLLER, |s| serve_admin(s, &controller)))?;
    let clients = listener("/run/orion-edge/exec.sock")?;
    for _ in 1..CONNECTIONS {
        let edge = edge.clone();
        let clients = clients.try_clone()?;
        thread::Builder::new()
            .name("orion-client".into())
            .spawn(move || accept(&clients, CLIENT, |s| serve_client(s, &edge)))?;
    }
    accept(&clients, CLIENT, |s| serve_client(s, &edge));
    Err(io::ErrorKind::BrokenPipe.into())
}
