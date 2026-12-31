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

/// Shared with the activation agent. Include suspend in all lease budgets.
#[cfg(target_os = "linux")]
pub fn boot_ms() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// Fixed encoding of the entire regional grant, including resource charges,
/// operation, UUID and node. The pinned worker needs only the opaque digest.
#[cfg(feature = "activation")]
pub fn assignment_digest(
    scope: orion_domain::Scope,
    lease: orion_placement::Lease,
    digest: [u8; 32],
) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(&("orion.flash.assignment.v1", scope, lease, digest))
        .map_err(|_| Code::InvalidArgument)?;
    Ok(Sha256::digest(bytes).into())
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    version: u16,
    image_and_locks: [u8; 32],
}
impl Hello {
    pub fn current() -> Self {
        Self {
            version: 2,
            image_and_locks: Sha256::digest(include_bytes!(
                "../../../third_party/checksums/flash.sha256"
            ))
            .into(),
        }
    }
    pub fn template_digest(&self) -> [u8; 32] {
        self.image_and_locks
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
    CreateStored,
    Inspect,
    Renew {
        until: u64,
    },
    Hibernate,
    HibernateStored,
    Discard,
    CheckClone,
    Resume,
    ResumeStored {
        checkpoint: [u8; 32],
    },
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
    /// Sequence zero opens the worker. The one slot after MAX_CALLS is
    /// reserved for a terminal command that cannot leave the session open.
    pub fn permits_sequence(&self, sequence: u64) -> bool {
        sequence <= MAX_CALLS
            || (sequence == MAX_CALLS + 1
                && matches!(self, Self::Terminate | Self::HibernateStored))
    }

    pub fn grant(&self) -> Option<Grant> {
        match self {
            Self::Hibernate
            | Self::Resume
            | Self::CreateStored
            | Self::HibernateStored
            | Self::ResumeStored { .. } => Some(Grant::Checkpoint),
            Self::Capability { grant, .. } => Some(*grant),
            Self::Module { .. } => Some(Grant::Module),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::ResumeStored { checkpoint } if *checkpoint == [0; 32] => {
                return Err(Code::InvalidArgument);
            }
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
        match self {
            Self::Exec { limit, .. }
            | Self::Capability { limit, .. }
            | Self::Module { limit, .. } => *limit,
            Self::HibernateStored => 64,
            _ => 0,
        }
    }
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub lease: Lease,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<[u8; 32]>,
    pub expires: u64,
    pub deadline: u64,
    pub sequence: u64,
    pub id: RequestId,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Owner {
    lease: Lease,
    expires: u64,
    assignment: Option<[u8; 32]>,
    stored: bool,
}
impl Command {
    pub fn owner(&self) -> Owner {
        Owner {
            lease: self.lease,
            expires: self.expires,
            assignment: self.assignment,
            stored: matches!(
                self.action,
                Action::CreateStored | Action::ResumeStored { .. }
            ),
        }
    }
    /// Only a successful, authenticated renewal may install the new deadline.
    pub fn accepted_expiry(&self) -> u64 {
        match self.action {
            Action::Renew { until } => until,
            _ => self.expires,
        }
    }
    pub fn accepted_owner(&self) -> Owner {
        self.next_owner(None)
    }
    /// Storage is selected once by the first authenticated action. Ordinary
    /// calls and lease extensions must preserve the original session mode.
    pub fn next_owner(&self, previous: Option<Owner>) -> Owner {
        Owner {
            expires: self.accepted_expiry(),
            ..previous.unwrap_or_else(|| self.owner())
        }
    }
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

    pub fn check(&self, owner: Option<Owner>, sequence: u64, now: u64) -> Result<()> {
        if self.sequence != sequence
            || (owner.is_none()
                != matches!(
                    self.action,
                    Action::Create
                        | Action::Resume
                        | Action::Discard
                        | Action::CreateStored
                        | Action::ResumeStored { .. }
                ))
            || owner.is_some_and(|prev| {
                (prev.lease, prev.expires, prev.assignment)
                    != (self.lease, self.expires, self.assignment)
            })
        {
            return Err(Code::StaleFence);
        }
        if (self.assignment.is_some() || self.action.grant().is_some()) && self.proof.is_none()
            || matches!(self.action, Action::HibernateStored) && !owner.is_some_and(|o| o.stored)
        {
            return Err(Code::Forbidden);
        }
        self.check_limits(now)
    }
    pub fn check_limits(&self, now: u64) -> Result<()> {
        if !self.action.permits_sequence(self.sequence) {
            return Err(Code::ResourceExhausted);
        }
        // Storage actions require explicit managed admission. Workspaces,
        // credentials and network remain inaccessible even with a broader policy.
        if let Some(digest) = self.assignment {
            if digest == [0; 32]
                || !matches!(
                    self.action,
                    Action::Create
                        | Action::CreateStored
                        | Action::HibernateStored
                        | Action::ResumeStored { .. }
                        | Action::Inspect
                        | Action::Renew { .. }
                        | Action::Terminate
                        | Action::Exec { .. }
                        | Action::Rewind
                )
            {
                return Err(Code::Forbidden);
            }
        } else if matches!(
            self.action,
            Action::Inspect
                | Action::Renew { .. }
                | Action::CreateStored
                | Action::HibernateStored
                | Action::ResumeStored { .. }
        ) {
            return Err(Code::Forbidden);
        }
        let horizon = now.saturating_add(if self.assignment.is_some() {
            14_000
        } else {
            LEASE_MS
        });
        if self.expires > horizon
            || self.deadline > self.expires
            || self.deadline <= now
            || self.deadline > now.saturating_add(3000)
            || matches!(self.action, Action::Renew{until} if until <= self.expires || until > horizon)
        {
            return Err(Code::DeadlineExceeded);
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
impl Streams {
    /// Only the final publication reply carries this digest. The safe-point
    /// acknowledgement preceding the image is deliberately empty.
    pub fn checkpoint(&self) -> Result<[u8; 32]> {
        if self.exit_code != 0
            || !self.stderr.is_empty()
            || self.stdout.len() != 64
            || !self
                .stdout
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(Code::OutcomeUnknown);
        }
        let mut digest = [0; 32];
        for (index, byte) in digest.iter_mut().enumerate() {
            let start = index * 2;
            *byte = u8::from_str_radix(&self.stdout[start..start + 2], 16)
                .map_err(|_| Code::OutcomeUnknown)?;
        }
        if digest == [0; 32] {
            return Err(Code::OutcomeUnknown);
        }
        Ok(digest)
    }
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
    fn storage_admission_survives_renewal_and_cannot_be_added_mid_session() {
        let mut cmd = Command {
            lease: Lease {
                scope: Scope {
                    org: OrganizationId::generate(),
                    project: ProjectId::generate(),
                },
                sandbox: SandboxId::generate(),
                generation: Generation::FIRST,
                fence: Fence::FIRST.next().unwrap(),
            },
            assignment: None,
            expires: 2000,
            deadline: 1200,
            sequence: 0,
            id: RequestId::generate(),
            proof: None,
            action: Action::CreateStored,
        };
        assert_eq!(cmd.check(None, 0, 100), Err(Code::Forbidden));
        cmd.proof = Some(Proof {
            policy_digest: String::new(),
            signature: String::new(),
        });
        assert_eq!(cmd.check(None, 0, 100), Err(Code::Forbidden));
        cmd.assignment = Some([1; 32]);
        assert_eq!(cmd.check(None, 0, 100), Ok(()));
        let stored = Some(cmd.next_owner(None));
        cmd.action = Action::Create;
        let ephemeral = Some(cmd.next_owner(None));
        cmd.action = Action::ResumeStored {
            checkpoint: [0; 32],
        };
        assert_eq!(cmd.check(None, 0, 100), Err(Code::InvalidArgument));
        cmd.action = Action::ResumeStored {
            checkpoint: [1; 32],
        };
        assert_eq!(cmd.check(None, 0, 100), Ok(()));
        assert_eq!(cmd.check(stored, 0, 100), Err(Code::StaleFence));
        let resumed = Some(cmd.next_owner(None));
        cmd.sequence = 1;
        cmd.action = Action::Renew { until: 3000 };
        assert_eq!(cmd.check(stored, 1, 100), Ok(()));
        let owners = [stored, resumed, ephemeral].map(|o| Some(cmd.next_owner(o)));
        cmd.sequence = 2;
        cmd.expires = 3000;
        cmd.action = Action::HibernateStored;
        assert_eq!(cmd.check(owners[0], 2, 100), Ok(()));
        assert_eq!(cmd.check(owners[1], 2, 100), Ok(()));
        assert_eq!(cmd.check(owners[2], 2, 100), Err(Code::Forbidden));
        cmd.sequence = MAX_CALLS + 1;
        assert_eq!(cmd.check(owners[0], MAX_CALLS + 1, 100), Ok(()));
        cmd.action = Action::Rewind;
        assert_eq!(
            cmd.check(owners[0], MAX_CALLS + 1, 100),
            Err(Code::ResourceExhausted)
        );
        cmd.action = Action::Terminate;
        assert_eq!(cmd.check(owners[0], MAX_CALLS + 1, 100), Ok(()));
        cmd.sequence += 1;
        assert_eq!(
            cmd.check(owners[0], MAX_CALLS + 2, 100),
            Err(Code::ResourceExhausted)
        );
        cmd.sequence = 2;
        cmd.action = Action::Hibernate;
        assert_eq!(cmd.check(owners[0], 2, 100), Err(Code::Forbidden));
        cmd.action = Action::Capability {
            grant: Grant::Read,
            input: "x".to_string(),
            limit: 5,
        };
        assert_eq!(cmd.check(owners[0], 2, 100), Err(Code::Forbidden));
    }

    #[test]
    fn checkpoint_reply_requires_canonical_nonzero_receipt_digest() {
        let mut out = Streams::default();
        for malformed in [
            String::new(),
            "a".repeat(63),
            "a".repeat(65),
            "00".repeat(32),
            "AB".repeat(32),
            "é".repeat(32),
            "gg".repeat(32),
        ] {
            out.stdout = malformed;
            assert_eq!(out.checkpoint(), Err(Code::OutcomeUnknown));
        }
        out.stdout = "ab".repeat(32);
        assert_eq!(out.checkpoint(), Ok([0xab; 32]));
        out.stderr = "invalid".into();
        assert_eq!(out.checkpoint(), Err(Code::OutcomeUnknown));
        out.stderr.clear();
        out.exit_code = 1;
        assert_eq!(out.checkpoint(), Err(Code::OutcomeUnknown));
    }

    #[test]
    fn managed_renewal_requires_live_authority_and_is_single_use() {
        let lease = Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        };
        let mut cmd = Command {
            lease,
            assignment: Some([1; 32]),
            expires: 2000,
            deadline: 1200,
            sequence: 1,
            id: RequestId::generate(),
            proof: None,
            action: Action::Renew { until: 13000 },
        };
        let old = Some(cmd.owner());
        assert_eq!(cmd.check(old, 1, 100), Err(Code::Forbidden));
        cmd.proof = Some(Proof {
            policy_digest: String::new(),
            signature: String::new(),
        });
        assert_eq!(cmd.check(None, 1, 100), Err(Code::StaleFence));
        assert_eq!(cmd.check(old, 1, 100), Ok(()));
        let next = Some(cmd.accepted_owner());
        assert_eq!(cmd.check(old, 1, 1200), Err(Code::DeadlineExceeded));
        assert_eq!(cmd.check(old, 1, 2000), Err(Code::DeadlineExceeded));
        assert_eq!(cmd.check(next, 1, 100), Err(Code::StaleFence));
        cmd.assignment = Some([2; 32]);
        assert_eq!(cmd.check(old, 1, 100), Err(Code::StaleFence));
        cmd.assignment = None;
        assert_eq!(cmd.check(Some(cmd.owner()), 1, 100), Err(Code::Forbidden));
        cmd.assignment = Some([1; 32]);
        for until in [1999, 2000, 14101, u64::MAX] {
            cmd.action = Action::Renew { until };
            assert_eq!(cmd.check(old, 1, 100), Err(Code::DeadlineExceeded));
        }
        cmd.expires = 13000;
        cmd.action = Action::Inspect;
        assert_eq!(cmd.check(next, 1, 100), Ok(()));
        cmd.action = Action::Hibernate;
        assert_eq!(cmd.check(next, 1, 100), Err(Code::Forbidden));
        cmd.action = Action::Terminate;
        cmd.proof = None;
        assert_eq!(cmd.check(next, 1, 100), Err(Code::Forbidden));
    }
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
            assignment: None,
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
        let owner = Some(cmd.owner());
        assert!(cmd.check(owner, 1, 100).is_ok());
        for bad in [
            None,
            Some(Owner {
                expires: 1021,
                ..cmd.owner()
            }),
            Some(Owner {
                lease: Lease {
                    fence: Fence::new(2).unwrap(),
                    ..lease
                },
                ..cmd.owner()
            }),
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
