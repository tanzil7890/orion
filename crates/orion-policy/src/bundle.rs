use crate::Policy;
use orion_errors::{Code, Result};
use orion_protocol::flash::{Command, Hello, Proof};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    policy: Policy,
    digest: String,
    signature: String,
}

pub struct Issuer {
    policy: Policy,
    key: Ed25519KeyPair,
    digest: String,
}
pub struct Verified {
    policy: Policy,
    key: Vec<u8>,
    digest: String,
}

fn signed_bytes(cmd: &Command, digest: &str) -> Result<Vec<u8>> {
    // Canonical tuple of typed fields. No maps, free-form roles or wall-clock extension.
    serde_json::to_vec(&(
        "orion.route.v1",
        Hello::current(),
        digest,
        cmd.lease,
        cmd.expires,
        cmd.deadline,
        cmd.sequence,
        cmd.id,
        &cmd.action,
    ))
    .map_err(|_| Code::InvalidArgument)
}
fn check(policy: &Policy, cmd: &Command, now: u64) -> Result<()> {
    if cmd.lease.scope.project != policy.project {
        return Err(Code::Forbidden);
    }
    if cmd.expires <= now
        || cmd.expires > now.saturating_add(30000)
        || cmd.deadline <= now
        || cmd.deadline > cmd.expires
        || cmd.deadline > now.saturating_add(3000)
    {
        return Err(Code::DeadlineExceeded);
    }
    cmd.action.validate()?;
    if let Some(grant) = cmd.action.grant() {
        policy.authorize(grant)?
    }
    Ok(())
}
fn verify(key: &[u8], message: &[u8], sig: &str) -> Result<()> {
    if sig.len() != 128 {
        return Err(Code::Forbidden);
    }
    let raw = hex::decode(sig).map_err(|_| Code::Forbidden)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, &raw)
        .map_err(|_| Code::Forbidden)
}
impl Issuer {
    pub fn new(input: &[u8], seed: &[u8]) -> Result<Self> {
        let policy = Policy::compile(input)?;
        let digest = policy.digest()?;
        let key = Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| Code::InvalidArgument)?;
        Ok(Self {
            policy,
            key,
            digest,
        })
    }
    pub fn policy(&self) -> &Policy {
        &self.policy
    }
    pub fn public(&self) -> &[u8] {
        self.key.public_key().as_ref()
    }
    pub fn bundle(&self) -> Result<Vec<u8>> {
        let message = format!("orion.policy.v1/{}", self.digest);
        let signature = hex::encode(self.key.sign(message.as_bytes()).as_ref());
        serde_json::to_vec(&Bundle {
            policy: self.policy.clone(),
            digest: self.digest.clone(),
            signature,
        })
        .map_err(|_| Code::Internal)
    }
    pub fn bind(&self, cmd: &mut Command, now: u64) -> Result<()> {
        check(&self.policy, cmd, now)?;
        let sig = self.key.sign(&signed_bytes(cmd, &self.digest)?);
        cmd.proof = Some(Proof {
            policy_digest: self.digest.clone(),
            signature: hex::encode(sig.as_ref()),
        });
        Ok(())
    }
}
impl Verified {
    pub fn load(bytes: &[u8], key: &[u8], expected_revision: u64) -> Result<Self> {
        if bytes.len() > 4608 {
            return Err(Code::InvalidArgument);
        }
        let bundle: Bundle = serde_json::from_slice(bytes).map_err(|_| Code::InvalidArgument)?;
        let policy =
            Policy::compile(&serde_json::to_vec(&bundle.policy).map_err(|_| Code::Internal)?)?;
        let digest = policy.digest()?;
        if bundle.digest != digest || policy.revision != expected_revision {
            return Err(Code::PreconditionFailed);
        }
        verify(
            key,
            format!("orion.policy.v1/{digest}").as_bytes(),
            &bundle.signature,
        )?;
        Ok(Self {
            policy,
            digest,
            key: key.to_owned(),
        })
    }
    pub fn policy(&self) -> &Policy {
        &self.policy
    }
    pub fn check(&self, cmd: &Command, now: u64) -> Result<()> {
        let proof = cmd.proof.as_ref().ok_or(Code::Forbidden)?;
        if proof.policy_digest != self.digest {
            return Err(Code::Forbidden);
        }
        verify(
            &self.key,
            &signed_bytes(cmd, &self.digest)?,
            &proof.signature,
        )?;
        check(&self.policy, cmd, now)
    }
}
