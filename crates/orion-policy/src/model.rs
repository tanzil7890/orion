use crate::Grant;
use orion_domain::ProjectId;
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::IpAddr;

pub const TOOL_SCHEMA: &str = r#"{"name":"orion.byte_count","version":1,"input":{"text":"utf8[0..1024]"},"output":{"bytes":"u16[0..1024]"}}"#;
pub fn tool_digest() -> String {
    hex::encode(Sha256::digest(TOOL_SCHEMA))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: u32,
    pub revision: u64,
    pub project: ProjectId,
    pub grants: Vec<Grant>,
    pub host: String,
    pub addresses: Vec<IpAddr>,
    pub port: u16,
    pub tool_digest: String,
}
impl Policy {
    pub fn compile(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > 4096 {
            return Err(Code::InvalidArgument);
        }
        let mut p: Self = serde_json::from_slice(bytes).map_err(|_| Code::InvalidArgument)?;
        if p.version != 1 || p.revision == 0 {
            return Err(Code::PreconditionFailed);
        }
        if p.grants.len() > 7 || p.addresses.len() > 8 || p.host.len() > 253 {
            return Err(Code::InvalidArgument);
        }
        p.grants.sort_unstable();
        p.addresses.sort_unstable();
        if p.grants.windows(2).any(|v| v[0] == v[1]) || p.addresses.windows(2).any(|v| v[0] == v[1])
        {
            return Err(Code::InvalidArgument);
        }
        if p.grants.contains(&Grant::Fetch)
            && (p.host.is_empty() || p.port != 443 || p.addresses.is_empty())
        {
            return Err(Code::InvalidArgument);
        }
        if p.grants.contains(&Grant::Tool) && p.tool_digest != tool_digest() {
            return Err(Code::PreconditionFailed);
        }
        Ok(p)
    }
    pub fn authorize(&self, grant: Grant) -> Result<()> {
        if self.grants.contains(&grant) {
            Ok(())
        } else {
            Err(Code::Forbidden)
        }
    }
    pub fn digest(&self) -> Result<String> {
        Ok(hex::encode(Sha256::digest(
            serde_json::to_vec(self).map_err(|_| Code::Internal)?,
        )))
    }
}
