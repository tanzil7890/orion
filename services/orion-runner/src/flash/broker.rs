//! A separate, unprivileged peer verifies every signed call before any effect.
use orion_errors::{Code, Result};
use orion_protocol::{Channel, flash::*, read_frame, write_frame};
use std::{
    fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
};
fn unknown<T>(_: T) -> Code {
    Code::OutcomeUnknown
}
#[derive(Default)]
pub struct Broker(Option<Channel>);
impl Broker {
    pub fn authorize(&mut self, cmd: &Command) -> Result<Streams> {
        if cmd.proof.is_none() {
            if self.0.is_some()
                || cmd.assignment.is_some()
                || cmd.action.grant().is_some()
                || matches!(
                    cmd.action,
                    Action::Discard | Action::CheckClone | Action::Inspect | Action::Renew { .. }
                )
            {
                return Err(Code::Forbidden);
            }
            return Ok(Streams::default());
        }
        if self.0.is_none() {
            if cmd.sequence != 0 {
                return Err(Code::Forbidden);
            }
            let path = "/broker/broker.sock";
            let dir = fs::symlink_metadata("/broker").map_err(unknown)?;
            let socket = fs::symlink_metadata(path).map_err(unknown)?;
            if !dir.is_dir()
                || dir.uid() != 60973
                || dir.mode() & 0o777 != 0o750
                || !socket.file_type().is_socket()
                || socket.uid() != 60973
                || socket.gid() != NODE_UID
                || socket.mode() & 0o777 != 0o660
            {
                return Err(Code::Forbidden);
            }
            self.0 = Some(Channel::new(
                UnixStream::connect(path).map_err(unknown)?,
                super::until(cmd.deadline),
            ))
        }
        let ch = self.0.as_mut().ok_or(Code::Unavailable)?;
        ch.until(super::until(cmd.deadline));
        write_frame(&mut *ch, cmd).map_err(unknown)?;
        let ack = read_frame::<Reply>(ch).map_err(unknown)?.verify(cmd)?;
        if matches!(cmd.action, Action::HibernateStored)
            && (ack.exit_code != 0 || !ack.stdout.is_empty() || !ack.stderr.is_empty())
        {
            return Err(Code::OutcomeUnknown);
        }
        Ok(ack)
    }
    pub fn save(&mut self, cmd: &Command, data: &[u8]) -> Result<Streams> {
        let ch = self.0.as_mut().ok_or(Code::Forbidden)?;
        write_image(&mut *ch, data).map_err(unknown)?;
        let output = read_frame::<Reply>(ch).map_err(unknown)?.verify(cmd)?;
        if matches!(cmd.action, Action::HibernateStored) {
            output.checkpoint()?;
        }
        Ok(output)
    }
    pub fn take(&mut self, cmd: &Command) -> Result<Vec<u8>> {
        let ch = self.0.as_mut().ok_or(Code::Forbidden)?;
        let bytes = read_image(&mut *ch).map_err(unknown)?;
        read_frame::<Reply>(ch).map_err(unknown)?.verify(cmd)?;
        Ok(bytes)
    }
}
