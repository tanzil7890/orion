//! Operator-provisioned service identities. No trust discovery, DNS, or
//! application traffic until the TLS handshake and both leaf checks finish.
use rustix::{
    fs::{self, Mode, OFlags},
    process::geteuid,
};
use rustls::{
    ClientConfig, CommonState, RootCertStore, ServerConfig,
    client::{Resumption, verify_server_name},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    server::{ParsedCertificate, WebPkiClientVerifier},
    version::TLS13,
};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(super) struct Profile {
    protocol: &'static [u8],
    pub server: &'static str,
    caller: &'static str,
    pub ready: &'static [u8],
}

pub(super) const ROUTE: Profile = Profile {
    protocol: b"orion.route.v1",
    server: "orion-node.internal",
    caller: "orion-edge.internal",
    ready: b"orion.route.v1 ready",
};
pub(super) const EXEC: Profile = Profile {
    protocol: b"orion.exec.v1",
    server: "orion-edge.internal",
    caller: "uid-60977.orion.internal",
    ready: b"orion.exec.v1 ready",
};

type Certificate = CertificateDer<'static>;

pub struct Identity {
    roots: RootCertStore,
    cert: Certificate,
    key: PrivateKeyDer<'static>,
    peer: Certificate,
}

#[expect(
    deprecated,
    reason = "Private TLS 1.3 development profile uses the locked ring provider without post-quantum key exchange"
)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn invalid<T>(_: T) -> io::Error {
    io::ErrorKind::InvalidData.into()
}

// Reject swapped service directories before opening the listener. Verify
// the configured and pinned names in addition to handshake verification.
fn check_name(cert: &Certificate, expected: &'static str) -> io::Result<()> {
    let parsed = ParsedCertificate::try_from(cert).map_err(invalid)?;
    verify_server_name(&parsed, &expected.try_into().map_err(invalid)?).map_err(invalid)
}

impl Identity {
    /// The trusted supervisor owns the parent. Require a private directory
    /// and four distinct, private files owned by this service account.
    pub fn load(path: &Path) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let root = File::from(fs::open(path, flags | OFlags::DIRECTORY, Mode::empty())?);
        let info = root.metadata()?;
        let uid = geteuid().as_raw();
        if !path.is_absolute() || info.uid() != uid || info.mode() & 0o7777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let read = |name: &str| -> io::Result<Vec<u8>> {
            let file = File::from(fs::openat(&root, name, flags, Mode::empty())?);
            let meta = file.metadata()?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != uid
                || !matches!(meta.mode() & 0o7777, 0o400 | 0o600)
                || !(1..=8192).contains(&meta.len())
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            if file.take(8193).read_to_end(&mut bytes)? as u64 != meta.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(bytes)
        };
        let mut roots = RootCertStore::empty();
        roots.add(read("ca.der")?.into()).map_err(invalid)?;
        let cert = read("cert.der")?.into();
        let peer = read("peer.der")?.into();
        if cert == peer {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            roots,
            cert,
            peer,
            key: PrivatePkcs8KeyDer::from(read("key.der")?).into(),
        })
    }

    pub(super) fn client(self) -> io::Result<(Arc<ClientConfig>, Certificate)> {
        check_name(&self.cert, ROUTE.caller)?;
        check_name(&self.peer, ROUTE.server)?;
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])
            .map_err(invalid)?
            .with_root_certificates(self.roots)
            .with_client_auth_cert(vec![self.cert], self.key)
            .map_err(invalid)?;
        config.alpn_protocols = vec![ROUTE.protocol.to_vec()];
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        Ok((Arc::new(config), self.peer))
    }

    pub(super) fn server(self, profile: Profile) -> io::Result<(Arc<ServerConfig>, Certificate)> {
        check_name(&self.cert, profile.server)?;
        check_name(&self.peer, profile.caller)?;
        let provider = provider();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(self.roots), provider.clone())
                .build()
                .map_err(invalid)?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])
            .map_err(invalid)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![self.cert], self.key)
            .map_err(invalid)?;
        config.alpn_protocols = vec![profile.protocol.to_vec()];
        config.send_tls13_tickets = 0;
        config.max_early_data_size = 0;
        Ok((Arc::new(config), self.peer))
    }
}

/// This supplements the standard chain, validity, purpose and server DNS
/// checks. A different leaf under the same CA cannot impersonate a service.
pub(super) fn pinned(
    conn: &CommonState,
    expected: &Certificate,
    profile: Profile,
) -> io::Result<()> {
    if conn.is_handshaking()
        || conn.alpn_protocol() != Some(profile.protocol)
        || conn.peer_certificates().and_then(|chain| chain.first()) != Some(expected)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
