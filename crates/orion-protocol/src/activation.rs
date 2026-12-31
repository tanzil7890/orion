//! Bounded, versioned envelopes for the regional control and node adapters.
//! The signature covers both the message type and the exact encoded bytes.
use crate::MAX_FRAME;
use orion_domain::{RequestId, Scope};
use orion_errors::{Code, Result};
use orion_placement::{Lease, Node};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Minimum total reservation for the development storage profile,
/// including the artifact. A sleeping checkpoint retains this charge.
pub const STORED_DISK_MIB: u32 = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub challenge: RequestId,
    pub node: Node,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub scope: Scope,
    pub lease: Lease,
    pub request: RequestId,
    pub challenge: RequestId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Start,
    StartStored,
    Hibernate,
    Resume { checkpoint: [u8; 32] },
    Inspect,
    Renew,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// One-use nonce from this particular node process.
    pub challenge: RequestId,
    /// Independent controller challenge, persisted before sending.
    pub ticket: RequestId,
    pub scope: Scope,
    pub lease: Lease,
    pub digest: [u8; 32],
    pub action: Action,
    pub budget_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Ready,
    Stopped,
    /// The broker synced this receipt and the exact worker exited.
    Hibernated {
        checkpoint: [u8; 32],
    },
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub command: Command,
    pub outcome: Outcome,
}

mod sealed {
    pub trait Tag {
        const PREFIX: &'static [u8];
    }
}
pub trait Message: sealed::Tag + Serialize + DeserializeOwned {}
impl sealed::Tag for Report {
    const PREFIX: &'static [u8] = b"orion.node.report.v1\0";
}
impl sealed::Tag for Command {
    const PREFIX: &'static [u8] = b"orion.control.command.v1\0";
}
impl sealed::Tag for Receipt {
    const PREFIX: &'static [u8] = b"orion.node.receipt.v1\0";
}
impl sealed::Tag for Offer {
    const PREFIX: &'static [u8] = b"orion.node.offer.v1\0";
}
impl Message for Offer {}
impl Message for Report {}
impl Message for Command {}
impl Message for Receipt {}

pub struct Signer(Ed25519KeyPair);

const SIGNATURE: usize = 64;

impl Signer {
    pub fn generate() -> Result<Self> {
        let key =
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| Code::Internal)?;
        Self::from_pkcs8(key.as_ref())
    }

    pub fn from_pkcs8(bytes: &[u8]) -> Result<Self> {
        Ed25519KeyPair::from_pkcs8(bytes)
            .map(Self)
            .map_err(|_| Code::InvalidArgument)
    }

    pub fn public(&self) -> [u8; 32] {
        self.0
            .public_key()
            .as_ref()
            .try_into()
            .expect("Ed25519 public key")
    }

    pub fn sign<T: Message>(&self, message: &T) -> Result<Vec<u8>> {
        let mut buffer = [0; MAX_FRAME];
        let mut writer = std::io::Cursor::new(&mut buffer[SIGNATURE..]);
        std::io::Write::write_all(&mut writer, T::PREFIX).map_err(|_| Code::Internal)?;
        serde_json::to_writer(&mut writer, message).map_err(|_| Code::PayloadTooLarge)?;
        let len = SIGNATURE + writer.position() as usize;
        let signature = self.0.sign(&buffer[SIGNATURE..len]);
        buffer[..SIGNATURE].copy_from_slice(signature.as_ref());
        Ok(buffer[..len].to_vec())
    }
}

pub fn verify<T: Message>(key: [u8; 32], bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_FRAME {
        return Err(Code::PayloadTooLarge);
    }
    let (signature, payload) = bytes
        .split_at_checked(SIGNATURE)
        .ok_or(Code::Unauthenticated)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(payload, signature)
        .map_err(|_| Code::Unauthenticated)?;
    let json = payload
        .strip_prefix(T::PREFIX)
        .ok_or(Code::Unauthenticated)?;
    serde_json::from_slice(json).map_err(|_| Code::InvalidArgument)
}

/// Control challenges, separate from commands that can change runner state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum Request {
    Heartbeat {
        node: orion_domain::NodeId,
        challenge: RequestId,
    },
    Offer {
        scope: Scope,
        lease: Lease,
        request: RequestId,
    },
}
impl sealed::Tag for Request {
    const PREFIX: &'static [u8] = b"orion.control.request.v1\0";
}
impl Message for Request {}

/// Signed envelopes are already encoded. Keep the existing length prefix
/// and absolute channel timeout without expanding binary signatures to JSON.
#[cfg(unix)]
pub fn send(channel: &mut crate::Channel, data: &[u8]) -> Result<()> {
    use std::io::Write;
    if !(SIGNATURE..=MAX_FRAME).contains(&data.len()) {
        return Err(Code::InvalidArgument);
    }
    channel
        .write_all(&(data.len() as u32).to_be_bytes())
        .and_then(|_| channel.write_all(data))
        .map_err(|_| Code::Unavailable)
}

#[cfg(unix)]
pub fn receive(channel: &mut crate::Channel) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut header = [0; 4];
    channel
        .read_exact(&mut header)
        .map_err(|_| Code::Unavailable)?;
    let len = u32::from_be_bytes(header) as usize;
    if !(SIGNATURE..=MAX_FRAME).contains(&len) {
        return Err(Code::InvalidArgument);
    }
    let mut data = vec![0; len];
    channel
        .read_exact(&mut data)
        .map_err(|_| Code::Unavailable)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_bad_keys_truncation_and_overflow_before_decode() {
        assert!(Signer::from_pkcs8(&[0; 32]).is_err());
        let key = Signer::generate().unwrap().public();
        assert_eq!(verify::<Command>(key, &[0; 4]), Err(Code::Unauthenticated));
        assert_eq!(
            verify::<Command>(key, &[0; MAX_FRAME + 1]),
            Err(Code::PayloadTooLarge)
        );
        assert_eq!(verify::<Receipt>(key, &[0; 64]), Err(Code::Unauthenticated));
    }
}
