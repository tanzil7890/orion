use crate::{
    calls::Calls,
    managed::{Authority, REGISTRY, Writer},
    store::{Vault, sync},
};
use orion_errors::{Code, Result};
use orion_policy::{Issuer, Verified};
use orion_protocol::{Channel, flash::*, read_frame, write_frame};
use orion_snapshot::{Lineage, RestoreCheck, SafePoint};
use ring::signature::KeyPair;
use std::{
    fs, io,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const BASE: &str = "/var/lib/orion-broker";
const SOCK: &str = "/run/orion-broker/broker.sock";
fn until(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms.saturating_sub(boot_ms()))
}
fn denied<T>(_: T) -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn unavailable<T>(_: T) -> Code {
    Code::Unavailable
}
struct Broker {
    policy: Verified,
    vault: Vault,
    creation: Mutex<()>,
    base: PathBuf,
}
struct Session {
    dir: PathBuf,
    owner: Lineage,
    access: Access,
}
enum Access {
    Workspace(Calls),
    Managed(Authority),
}
fn writer(cmd: &Command) -> Result<Writer> {
    Ok(Writer {
        lease: cmd.lease,
        assignment: cmd.assignment.ok_or(Code::Forbidden)?,
    })
}
impl Broker {
    fn open(&self, cmd: &Command) -> Result<Session> {
        let _guard = self.creation.lock().map_err(unavailable)?;
        let base = &self.base;
        let l = cmd.lease;
        let create = matches!(cmd.action, Action::Create | Action::CreateStored);
        if create
            && fs::read_dir(base)
                .map_err(unavailable)?
                .filter(|entry| !matches!(entry, Ok(e) if e.file_name() == REGISTRY))
                .take(32)
                .count()
                == 32
        {
            return Err(Code::ResourceExhausted);
        }
        let (dir, managed) = if cmd.assignment.is_some() {
            self.policy.check(cmd, boot_ms())?;
            let writer = writer(cmd)?;
            let signer = self.vault.keys.signer();
            let authority = match cmd.action {
                Action::CreateStored => Authority::create(base, writer, signer)?,
                Action::ResumeStored { checkpoint } => {
                    Authority::resume(base, writer, checkpoint, signer)?
                }
                _ => return Err(Code::Forbidden),
            };
            (
                base.join(format!("managed-{}", writer.name())),
                Some(authority),
            )
        } else {
            (
                base.join(format!("{}-{}-{}", l.scope.org, l.scope.project, l.sandbox)),
                None,
            )
        };
        if create {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(unavailable)?;
            if managed.is_none() {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(dir.join("files"))
                    .map_err(unavailable)?;
            }
            sync(&dir)?;
            sync(base)?;
        }
        let owner = Lineage::open(&dir)?;
        let access = match managed {
            Some(authority) => Access::Managed(authority),
            None => Access::Workspace(Calls::new(&dir, self.policy.policy(), until(cmd.expires))?),
        };
        Ok(Session { dir, owner, access })
    }
    fn handle(&self, s: &mut Session, cmd: &Command, channel: &mut Channel) -> Result<Streams> {
        let mut out = Streams::default();
        let digest = &cmd.proof.as_ref().ok_or(Code::Forbidden)?.policy_digest;
        let keys = &self.vault.keys;
        if let Access::Managed(authority) = &s.access {
            cmd.check_limits(boot_ms())?;
            if !matches!(cmd.action, Action::ResumeStored { .. }) {
                authority.active(writer(cmd)?, keys.signer())?;
            }
        }
        match cmd.action {
            Action::Capability { .. } => {
                let Access::Workspace(calls) = &mut s.access else {
                    return Err(Code::Forbidden);
                };
                out.stdout = calls.call(self.policy.policy(), cmd, until(cmd.deadline))?
            }
            Action::Hibernate
            | Action::Resume
            | Action::HibernateStored
            | Action::ResumeStored { .. } => {
                // One signed command is in flight. All file, network, tool
                // and secret calls finish synchronously on this same session.
                let start = Instant::now();
                let dir = &s.dir;
                let end = until(cmd.deadline);
                let context = self.vault.context(dir, cmd.lease, digest)?;
                let workspace = match &s.access {
                    Access::Workspace(calls) => calls.checkpoint(end)?,
                    // No filesystem mount, tool registry or secret provider.
                    Access::Managed(_) => b"orion.flash.no-workspace.v1".to_vec(),
                };
                let revalidate = || {
                    self.policy.check(cmd, boot_ms())?;
                    if self.vault.context(dir, cmd.lease, digest)? != context {
                        return Err(Code::Forbidden);
                    }
                    Ok(())
                };
                if matches!(cmd.action, Action::Hibernate | Action::HibernateStored) {
                    let point = SafePoint::acquire(context, workspace, end)?;
                    reply(channel, cmd, Ok(Streams::default())).map_err(unavailable)?;
                    let prepared = Instant::now();
                    let image = read_image(channel).map_err(unavailable);
                    let received = Instant::now();
                    let result = image.and_then(|bytes| {
                        let digest =
                            s.owner
                                .commit_evidence(point, bytes, keys, keys.signer(), || {
                                    revalidate()?;
                                    if let Access::Managed(authority) = &s.access {
                                        authority.active(writer(cmd)?, keys.signer())?;
                                    }
                                    Ok(())
                                })?;
                        if let Access::Managed(authority) = &mut s.access {
                            revalidate()?;
                            authority.publish(writer(cmd)?, *digest.as_bytes(), keys.signer())?;
                            revalidate()?;
                            out.stdout = hex::encode(digest.as_bytes());
                        }
                        Ok(())
                    });
                    // Fixed timing fields only, with no VM data or identifiers.
                    eprintln!(
                        "ORION_CHECKPOINT_US barrier={} receive={} publish={} ok={}",
                        (prepared - start).as_micros(),
                        (received - prepared).as_micros(),
                        received.elapsed().as_micros(),
                        result.is_ok()
                    );
                    result?;
                } else {
                    let workspace = Zeroizing::new(workspace);
                    let check = RestoreCheck {
                        destination: context,
                        workspace: &workspace,
                        keys,
                        public_key: keys.signer().public_key().as_ref(),
                        deadline: end,
                    };
                    let data = if let Access::Managed(authority) = &mut s.access {
                        let Action::ResumeStored { checkpoint } = cmd.action else {
                            return Err(Code::Forbidden);
                        };
                        let data = s.owner.restore_handoff(
                            check,
                            authority.source_fence(),
                            checkpoint,
                            || {
                                revalidate()?;
                                authority.advance(writer(cmd)?, checkpoint, keys.signer())
                            },
                        )?;
                        revalidate()?;
                        authority.active(writer(cmd)?, keys.signer())?;
                        data
                    } else if s.owner.legacy()? {
                        self.vault
                            .take_legacy(&mut s.owner, cmd.lease, digest, revalidate)?
                    } else {
                        s.owner
                            .restore(&check, revalidate)
                            .map_err(|err| match err {
                                Code::NotFound | Code::InvalidArgument | Code::StaleFence => {
                                    Code::IncompatibleTemplate
                                }
                                other => other,
                            })?
                    };
                    reply(channel, cmd, Ok(Streams::default())).map_err(unavailable)?;
                    write_image(channel, &data).map_err(unavailable)?;
                    eprintln!(
                        "ORION_CHECKPOINT_US resume_send={}",
                        start.elapsed().as_micros()
                    );
                }
            }
            Action::Discard | Action::Terminate => {
                if let Access::Managed(authority) = &mut s.access {
                    s.owner.current()?;
                    authority.retire(writer(cmd)?, keys.signer())?;
                    // An active managed writer has no workspace or live
                    // checkpoint. Never recursively delete unexpected data.
                    s.owner.current()?;
                    fs::remove_dir(&s.dir).map_err(unavailable)?;
                } else {
                    fs::remove_dir_all(&s.dir).map_err(unavailable)?;
                }
                sync(&self.base)?;
            }
            Action::CheckClone | Action::Rewind => orion_secret_broker::allow_copy(&s.dir)?,
            Action::Module { .. } | Action::Exec { .. } | Action::Create | Action::CreateStored => {
            }
            Action::Inspect | Action::Renew { .. } if cmd.assignment.is_some() => {}
            Action::Inspect | Action::Renew { .. } => return Err(Code::Forbidden),
        }
        if cmd.assignment.is_some() {
            cmd.check_limits(boot_ms())?;
        }
        Ok(out)
    }
    fn serve(&self, stream: UnixStream) -> io::Result<()> {
        let mut ch = Channel::new(stream, Instant::now() + Duration::from_secs(3));
        let mut owner = None;
        let mut session = None;
        for sequence in 0..=MAX_CALLS + 1 {
            let cmd: Command = read_frame(&mut ch)?;
            let now = boot_ms();
            cmd.check(owner, sequence, now).map_err(denied)?;
            self.policy.check(&cmd, now).map_err(denied)?;
            ch.until(until(cmd.deadline));
            // Ephemeral signed activation remains authentication-only.
            // The first signed frame selects storage for the whole session.
            if cmd.assignment.is_some()
                && session.is_none()
                && !matches!(
                    cmd.action,
                    Action::CreateStored | Action::ResumeStored { .. }
                )
            {
                cmd.check_limits(boot_ms()).map_err(denied)?;
                reply(&mut ch, &cmd, Ok(Streams::default()))?;
                if matches!(cmd.action, Action::Terminate) {
                    break;
                }
                owner = Some(cmd.next_owner(owner));
                ch.until(until(cmd.accepted_expiry()));
                continue;
            }
            if owner.is_none() {
                session = Some(match self.open(&cmd) {
                    Ok(s) => s,
                    Err(e) => return reply(&mut ch, &cmd, Err(e)),
                })
            }
            let s = session.as_mut().ok_or(io::ErrorKind::InvalidInput)?;
            let result = self.handle(s, &cmd, &mut ch);
            let finish = matches!(
                cmd.action,
                Action::Hibernate | Action::HibernateStored | Action::Discard | Action::Terminate
            ) || (matches!(cmd.action, Action::Resume) || cmd.assignment.is_some())
                && result.is_err();
            if finish {
                drop(session.take())
            }
            reply(&mut ch, &cmd, result)?;
            if finish {
                break;
            }
            owner = Some(cmd.next_owner(owner));
            ch.until(until(cmd.accepted_expiry()));
        }
        Ok(())
    }
}
fn reply(ch: &mut Channel, cmd: &Command, result: Result<Streams>) -> io::Result<()> {
    write_frame(
        ch,
        &Reply {
            sequence: cmd.sequence,
            id: cmd.id,
            result,
        },
    )
}
pub fn start() -> io::Result<()> {
    use rustix::process::{
        DumpableBehavior::NotDumpable, dumpable_behavior, set_dumpable_behavior,
    };
    set_dumpable_behavior(NotDumpable)?;
    if dumpable_behavior()? != NotDumpable {
        return Err(denied(()));
    }

    let config = Path::new("/run/orion-flash-config");
    if std::env::args().nth(1).as_deref() == Some("compile") {
        let issuer = Issuer::new(
            &fs::read(config.join("policy"))?,
            &fs::read(config.join("issuer"))?,
        )
        .map_err(denied)?;
        fs::write(config.join("public"), issuer.public())?;
        return fs::write(config.join("bundle"), issuer.bundle().map_err(denied)?);
    }
    if rustix::process::geteuid().as_raw() != 60973 {
        return Err(denied(()));
    }
    let revision = fs::read_to_string(config.join("revision"))?
        .trim()
        .parse()
        .map_err(denied)?;
    let b = Arc::new(Broker {
        policy: Verified::load(
            &fs::read(config.join("bundle"))?,
            &fs::read(config.join("public"))?,
            revision,
        )
        .map_err(denied)?,
        vault: Vault::new(&Zeroizing::new(fs::read(config.join("vault"))?)).map_err(denied)?,
        creation: Mutex::new(()),
        base: PathBuf::from(BASE),
    });
    let listener = UnixListener::bind(SOCK)?;
    fs::set_permissions(SOCK, fs::Permissions::from_mode(0o660))?;
    for stream in listener.incoming().flatten() {
        let Ok(peer) = rustix::net::sockopt::socket_peercred(&stream) else {
            continue;
        };
        if !matches!(peer.uid.as_raw(), 60971 | 60972)
            || peer.gid.as_raw() != NODE_UID
            || Arc::strong_count(&b) > 2
        {
            continue;
        }
        let shared = b.clone();
        std::thread::Builder::new().spawn(move || {
            if let Err(e) = shared.serve(stream) {
                eprintln!("broker channel closed {:?}", e.kind())
            }
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/conformance/capabilities/session.rs"]
mod tests;
