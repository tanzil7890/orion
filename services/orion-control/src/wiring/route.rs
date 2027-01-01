//! Private regional issuer. No listener and no SQL on the execution path.
use orion_crypto::route_token::{Binding, MAX_TTL_MS, Signer, Update};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use orion_placement::Lease;
use orion_store::Pool;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Authority<'a> {
    pub scheduler: &'a Pool,
    pub signer: &'a Signer,
}

/// Deliver the token privately to the authenticated subject. Only the update
/// is intended for directory replication. Neither belongs in logs.
pub struct Grant {
    pub binding: Binding,
    pub token: String,
    pub update: String,
    pub expires_ms: u64,
}

impl Authority<'_> {
    /// The caller supplies the authenticated principal, authorized scope,
    /// current policy digest and expected assignment. Readiness, region,
    /// revision and the maximum grant window come from the locked database.
    pub fn issue(
        &self,
        scope: Scope,
        lease: Lease,
        subject: &str,
        policy: [u8; 32],
    ) -> Result<Grant> {
        let window = self
            .scheduler
            .transaction(scope, |r| r.route_window(lease))?;
        let issued_ms = window.issued_ms;
        let expires_ms = window.expires_ms.min(issued_ms.saturating_add(MAX_TTL_MS));
        let binding = Binding {
            scope,
            lease,
            region: window.region,
            revision: window.revision.get(),
            policy,
        };
        let token = self
            .signer
            .issue(&binding, subject, issued_ms, expires_ms)?;
        let update = self.signer.publish(&Update {
            binding: binding.clone(),
            revoked: false,
            issued_ms,
            expires_ms,
        })?;
        Ok(Grant {
            binding,
            token,
            update,
            expires_ms,
        })
    }

    /// Stop issuing for this revision first. The negative update can then
    /// reach replicas during an outage without reading the database.
    pub fn revoke(&self, binding: &Binding) -> Result<String> {
        let issued_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Code::Unavailable)?
            .as_millis()
            .try_into()
            .map_err(|_| Code::Unavailable)?;
        self.signer.publish(&Update {
            binding: binding.clone(),
            revoked: true,
            issued_ms,
            expires_ms: issued_ms.saturating_add(MAX_TTL_MS),
        })
    }
}
