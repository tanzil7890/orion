use super::*;
use sha2::{Digest, Sha256};

#[derive(PartialEq, Eq, Hash)]
pub struct IdempotencyKey {
    principal: Principal,
    target: Option<SandboxId>,
    kind: Kind,
    key: String,
}
impl IdempotencyKey {
    /// One method and normalized route per kind, scoped to the typed target.
    pub fn route(&self) -> (Kind, Option<SandboxId>) {
        (self.kind, self.target)
    }

    /// The store binds the principal and route separately. Never persist
    /// the caller's original retry key or its serialized request body.
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"orion:idempotency-key:v1\0");
        hash.update(self.key.as_bytes());
        hash.finalize().into()
    }

    pub fn for_action(
        principal: Principal,
        value: &str,
        action: &Mutation,
    ) -> Result<(Self, [u8; 32])> {
        if !(16..=128).contains(&value.len())
            || !value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(Code::InvalidArgument);
        }
        // Each kind has one HTTP method and normalized route. The typed
        // input includes If-Match. Ordered sets and maps normalize ordering.
        let (target, kind) = match action {
            Mutation::Create(_) => (None, Kind::Create),
            Mutation::Change { target, kind, .. } => (Some(*target), *kind),
        };
        let mut digest = Sha256::new();
        digest.update(b"orion:mutation:v1\0");
        digest.update(serde_json::to_vec(action).map_err(|_| Code::Internal)?);
        Ok((
            Self {
                principal,
                target,
                kind,
                key: value.into(),
            },
            digest.finalize().into(),
        ))
    }
}
