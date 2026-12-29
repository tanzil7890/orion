//! Separate channel for one Flash lease, one in-flight request, no pipelining.
use crate::Lease;
use orion_domain::RequestId;
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::unix::net::UnixStream;

pub const NODE_UID: u32 = 60970;
pub const LEASE_MS: u64 = 30_000;
pub const MAX_CALLS: u64 = 4096;
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    version: u16,
    image_and_locks: [u8; 32],
}
impl Hello {
    pub fn current() -> Self {
        Self {
            version: 1,
            image_and_locks: Sha256::digest(include_bytes!(
                "../../../third_party/checksums/flash.sha256"
            ))
            .into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grant {
    Read,
    Write,
    Fetch,
    Tool,
    Secret,
    Checkpoint,
    Module,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub policy_digest: String,
    pub signature: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Create,
    Hibernate,
    Discard,
    CheckClone,
    Resume,
    Capability {
        grant: Grant,
        input: String,
        limit: usize,
    },
    Module {
        wasm: String,
        arg: i32,
        limit: usize,
    },
    Exec {
        component: String,
        limit: usize,
    },
    Rewind,
    Terminate,
}
impl Action {
    pub fn grant(&self) -> Option<Grant> {
        match self {
            Self::Hibernate | Self::Resume => Some(Grant::Checkpoint),
            Self::Capability { grant, .. } => Some(*grant),
            Self::Module { .. } => Some(Grant::Module),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Module { wasm, limit, .. }
                if !(16..=4096).contains(&wasm.len())
                    || !wasm.len().is_multiple_of(2)
                    || !wasm.bytes().all(|c| c.is_ascii_hexdigit())
                    || !(1..=256).contains(limit) =>
            {
                return Err(Code::InvalidArgument);
            }
            Self::Capability {
                grant,
                input,
                limit,
            } if matches!(grant, Grant::Module | Grant::Checkpoint)
                || input.len() > 2048
                || !(1..=2048).contains(limit) =>
            {
                return Err(Code::InvalidArgument);
            }
            _ => {}
        }
        if let Self::Exec { component, limit } = self {
            if !(1..=256).contains(limit) {
                return Err(Code::InvalidArgument);
            }
            match component.as_str() {
                "read" | "increment" | "identity" | "fixture" | "fail" | "trap" | "spin"
                | "flood" => {}
                s if s
                    .strip_prefix("echo:")
                    .is_some_and(|v| (1..=128).contains(&v.len())) => {}
                _ => return Err(Code::InvalidArgument),
            }
        }
        Ok(())
    }
    pub fn limit(&self) -> usize {
        if let Self::Exec { limit, .. }
        | Self::Capability { limit, .. }
        | Self::Module { limit, .. } = self
        {
            *limit
        } else {
            0
        }
    }
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub lease: Lease,
    pub expires: u64,
    pub deadline: u64,
    pub sequence: u64,
    pub id: RequestId,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}
impl Command {
    pub fn reusable(&self, result: &Result<Streams>) -> bool {
        matches!(result, Ok(_) | Err(Code::ResourceExhausted))
            || (matches!(self.action, Action::Capability { .. })
                && matches!(
                    result,
                    Err(Code::InvalidArgument
                        | Code::Forbidden
                        | Code::NotFound
                        | Code::PayloadTooLarge)
                ))
    }

    pub fn check(&self, owner: Option<(Lease, u64)>, sequence: u64, now: u64) -> Result<()> {
        if self.sequence != sequence
            || (owner.is_none()
                != matches!(
                    self.action,
                    Action::Create | Action::Resume | Action::Discard
                ))
            || owner.is_some_and(|prev| prev != (self.lease, self.expires))
        {
            return Err(Code::StaleFence);
        }
        if self.expires > now.saturating_add(LEASE_MS)
            || self.deadline > self.expires
            || self.deadline <= now
            || self.deadline > now.saturating_add(3000)
        {
            return Err(Code::DeadlineExceeded);
        }
        if self.action.grant().is_some() && self.proof.is_none() {
            return Err(Code::Forbidden);
        }
        self.action.validate()
    }
}
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Streams {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub sequence: u64,
    pub id: RequestId,
    pub result: Result<Streams>,
}
impl Reply {
    pub fn verify(self, cmd: &Command) -> Result<Streams> {
        if (self.sequence, self.id) != (cmd.sequence, cmd.id) {
            return Err(Code::OutcomeUnknown);
        }
        let output = self.result?;
        if !(0..=1).contains(&output.exit_code)
            || output.stdout.len() + output.stderr.len() > cmd.action.limit()
            || (cmd.action.limit() == 0 && output.exit_code != 0)
        {
            return Err(Code::OutcomeUnknown);
        }
        Ok(output)
    }
}
/// EOF cancels the active call. The writer keeps the return half open.
/// A pipelined frame during execution also violates this contract.
pub fn idle(stream: &UnixStream) -> bool {
    use rustix::net::{RecvFlags, recv};
    matches!(
        recv(
            stream,
            &mut [0u8; 1][..],
            RecvFlags::PEEK | RecvFlags::DONTWAIT
        ),
        Err(rustix::io::Errno::AGAIN)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::*;
    #[test]
    fn reject_stale_authority_and_untrusted_outputs() {
        let lease = Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        };
        let cmd = Command {
            proof: None,
            lease,
            expires: 1020,
            deadline: 120,
            sequence: 1,
            id: RequestId::generate(),
            action: Action::Exec {
                component: "increment".into(),
                limit: 1,
            },
        };
        let owner = Some((lease, 1020));
        assert!(cmd.check(owner, 1, 100).is_ok());
        for bad in [
            None,
            Some((lease, 1021)),
            Some((
                Lease {
                    fence: Fence::new(2).unwrap(),
                    ..lease
                },
                1020,
            )),
        ] {
            assert_eq!(cmd.check(bad, 1, 100), Err(Code::StaleFence));
        }
        assert_eq!(cmd.check(owner, 2, 100), Err(Code::StaleFence));
        assert_eq!(cmd.check(owner, 1, 120), Err(Code::DeadlineExceeded));
        let reply = Reply {
            id: cmd.id,
            sequence: 1,
            result: Ok(Streams {
                stdout: "ab".to_owned(),
                ..Default::default()
            }),
        };
        assert!(matches!(reply.verify(&cmd), Err(Code::OutcomeUnknown)));
        assert!(
            Action::Exec {
                component: "process".into(),
                limit: 1
            }
            .validate()
            .is_err()
        );
        let mut hello = Hello::current();
        hello.version += 1;
        assert_ne!(hello, Hello::current());
    }
}
#[cfg(test)]
#[path = "../../../tools/protocol-fuzzer/mutations.rs"]
mod mutations;

pub const MAX_IMAGE: usize = 48 * 1024 * 1024;
pub fn write_image(mut stream: impl std::io::Write, data: &[u8]) -> std::io::Result<()> {
    if !(1..=MAX_IMAGE).contains(&data.len()) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(data)
}
pub fn read_image(mut stream: impl std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut len = [0; 4];
    stream.read_exact(&mut len)?;
    let size = u32::from_be_bytes(len) as usize;
    if !(1..=MAX_IMAGE).contains(&size) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(data)
}
