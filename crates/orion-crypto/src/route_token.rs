//! Offline execution authority. The controller holds the dedicated signing
//! key. Edge and node require independently provisioned verification keys.
//! These credentials are bearer secrets. Do not log the wire representation.
use orion_domain::{RouteTokenId, Scope};
use orion_errors::{Code, Result};
use orion_placement::Lease;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

pub const MAX_TTL_MS: u64 = 10_000;
/// Limit applies to the complete hexadecimal wire representation.
pub const MAX_ENVELOPE: usize = 3072;
const MAX_KEYS: usize = 4;
const SIGNATURE: usize = 64;
const EXEC: &[u8] = b"orion.route.exec.v1\0";
const DIRECTORY: &[u8] = b"orion.route.directory.v1\0";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub scope: Scope,
    pub lease: Lease,
    pub region: String,
    pub policy: [u8; 32],
    pub revision: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub binding: Binding,
    pub revoked: bool,
    pub issued_ms: u64,
    pub expires_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    iss: String,
    aud: String,
    allowed_actions: [String; 1],
    pub binding: Binding,
    pub subject: String,
    pub jti: RouteTokenId,
    pub issued_ms: u64,
    pub expires_ms: u64,
}

fn label(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
}

impl Binding {
    fn check(&self, issued: u64, expires: u64, now: u64) -> Result<()> {
        if !label(&self.region)
            || self.revision == 0
            || self.policy == [0; 32]
            || self.lease.id.get_version_num() != 4
            || self.lease.id.as_bytes()[8] & 0xc0 != 0x80
            || self.lease.resources.slots != 1
        {
            return Err(Code::InvalidArgument);
        }
        self.lease.resources.validate()?;
        if issued > now || expires <= now || expires - issued > MAX_TTL_MS {
            return Err(Code::DeadlineExceeded);
        }
        Ok(())
    }
}

pub struct Signer {
    kid: u32,
    key: Ed25519KeyPair,
}

impl Signer {
    pub fn from_pkcs8(kid: u32, bytes: &[u8]) -> Result<Self> {
        if kid == 0 {
            return Err(Code::InvalidArgument);
        }
        let key = Ed25519KeyPair::from_pkcs8(bytes).map_err(|_| Code::InvalidArgument)?;
        Ok(Self { kid, key })
    }

    pub fn public(&self) -> [u8; 32] {
        self.key
            .public_key()
            .as_ref()
            .try_into()
            .expect("Ed25519 public key")
    }

    fn sign(&self, domain: &[u8], body: &impl Serialize) -> Result<String> {
        let mut raw = [0_u8; MAX_ENVELOPE / 2];
        let (signature, signed) = raw.split_at_mut(SIGNATURE);
        signed[..4].copy_from_slice(&self.kid.to_be_bytes());
        let offset = 4 + domain.len();
        signed[4..offset].copy_from_slice(domain);
        let mut cursor = std::io::Cursor::new(&mut signed[offset..]);
        serde_json::to_writer(&mut cursor, body).map_err(|_| Code::PayloadTooLarge)?;
        let end = offset + cursor.position() as usize;
        signature.copy_from_slice(self.key.sign(&signed[..end]).as_ref());
        Ok(hex::encode(&raw[..SIGNATURE + end]))
    }

    /// The caller authenticates the subject, checks exec permission and
    /// obtains all routing fields and the expiry bound from current authority.
    pub fn issue(
        &self,
        binding: &Binding,
        subject: &str,
        now_ms: u64,
        expires_ms: u64,
    ) -> Result<String> {
        binding.check(now_ms, expires_ms, now_ms)?;
        if !label(subject) {
            return Err(Code::InvalidArgument);
        }
        self.sign(
            EXEC,
            &Claims {
                iss: "orion-control".into(),
                aud: "orion-data-plane".into(),
                allowed_actions: ["exec".into()],
                binding: binding.clone(),
                subject: subject.to_owned(),
                jti: RouteTokenId::generate(),
                issued_ms: now_ms,
                expires_ms,
            },
        )
    }

    pub fn publish(&self, update: &Update) -> Result<String> {
        update
            .binding
            .check(update.issued_ms, update.expires_ms, update.issued_ms)?;
        self.sign(DIRECTORY, update)
    }
}

/// An operator-controlled overlapping key set. Retired IDs cannot be reintroduced
/// by delayed configuration updates. Never fetch a key based on client input.
#[derive(Clone)]
pub struct Verifier {
    keys: BTreeMap<u32, [u8; 32]>,
    latest: u32,
}

impl Verifier {
    pub fn new(kid: u32, key: [u8; 32]) -> Result<Self> {
        let mut ring = Self {
            keys: BTreeMap::new(),
            latest: 0,
        };
        ring.rotate(kid, key)?;
        Ok(ring)
    }

    pub fn rotate(&mut self, kid: u32, key: [u8; 32]) -> Result<()> {
        if kid <= self.latest || key == [0; 32] || self.keys.values().any(|known| *known == key) {
            return Err(Code::InvalidArgument);
        }
        if self.keys.len() == MAX_KEYS {
            return Err(Code::ResourceExhausted);
        }
        self.keys.insert(kid, key);
        self.latest = kid;
        Ok(())
    }

    pub fn retire(&mut self, kid: u32) -> Result<()> {
        self.keys.remove(&kid).ok_or(Code::NotFound)?;
        Ok(())
    }

    fn open<T: DeserializeOwned>(&self, domain: &[u8], wire: &str) -> Result<T> {
        if wire.len() > MAX_ENVELOPE {
            return Err(Code::PayloadTooLarge);
        }
        if wire.len() <= (SIGNATURE + 4 + domain.len()) * 2
            || !wire.len().is_multiple_of(2)
            || !wire
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(Code::Unauthenticated);
        }
        let mut raw = [0_u8; MAX_ENVELOPE / 2];
        let data = &mut raw[..wire.len() / 2];
        hex::decode_to_slice(wire, data).map_err(|_| Code::Unauthenticated)?;
        let (signature, signed) = data.split_at(SIGNATURE);
        let kid = u32::from_be_bytes(signed[..4].try_into().map_err(|_| Code::Unauthenticated)?);
        let key = self.keys.get(&kid).ok_or(Code::Unauthenticated)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(signed, signature)
            .map_err(|_| Code::Unauthenticated)?;
        let payload = signed[4..]
            .strip_prefix(domain)
            .ok_or(Code::Unauthenticated)?;
        serde_json::from_slice(payload).map_err(|_| Code::InvalidArgument)
    }

    pub fn verify(&self, token: &str, now_ms: u64) -> Result<Claims> {
        let claims = self.open::<Claims>(EXEC, token)?;
        if claims.iss != "orion-control"
            || claims.aud != "orion-data-plane"
            || claims.allowed_actions != ["exec"]
            || !label(&claims.subject)
        {
            return Err(Code::Forbidden);
        }
        claims
            .binding
            .check(claims.issued_ms, claims.expires_ms, now_ms)?;
        Ok(claims)
    }

    pub fn update(&self, signed: &str, now_ms: u64) -> Result<Update> {
        let update = self.open::<Update>(DIRECTORY, signed)?;
        update
            .binding
            .check(update.issued_ms, update.expires_ms, now_ms)?;
        Ok(update)
    }
}

#[cfg(test)]
mod tests;
