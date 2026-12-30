use orion_errors::{Code, Result};
use orion_fs_broker::Mount;
use orion_policy::Policy;
use orion_protocol::flash::{Action, Command, Grant};
use orion_secret_broker::Provider;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use std::{path::Path, time::Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    path: String,
    data: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sign {
    reference: String,
    message: String,
}

pub struct Calls {
    dir: std::path::PathBuf,
    files: Mount,
    tools: orion_exec::Registry,
    provider: Provider,
}
impl Calls {
    pub fn new(dir: &Path, policy: &Policy, expires: Instant) -> Result<Self> {
        let mut dev = vec![0; 32];
        SystemRandom::new()
            .fill(&mut dev)
            .map_err(|_| Code::Unavailable)?;
        let mut provider = Provider::development(dev, expires);
        if dir
            .join("revoked")
            .try_exists()
            .map_err(|_| Code::Unavailable)?
        {
            provider.revoke()
        }
        Ok(Self {
            dir: dir.to_owned(),
            files: Mount::open(&dir.join("files"), policy.authorize(Grant::Write).is_ok())?,
            tools: orion_exec::Registry::default(),
            provider,
        })
    }
    pub fn checkpoint(&self, end: Instant) -> Result<Vec<u8>> {
        self.files.checkpoint(end)
    }
    pub fn call(&mut self, p: &Policy, cmd: &Command, end: Instant) -> Result<String> {
        let Action::Capability {
            grant,
            input,
            limit,
        } = &cmd.action
        else {
            return Err(Code::InvalidArgument);
        };
        p.authorize(*grant)?;
        let out = match grant {
            Grant::Read => self.files.read(input, *limit, end)?,
            Grant::Write => {
                let data: Write = serde_json::from_str(input).map_err(|_| Code::InvalidArgument)?;
                self.files.write(&data.path, &data.data, end)?;
                String::new()
            }
            Grant::Fetch => {
                let mut m = orion_net_broker::Meter {
                    sandbox: cmd.lease.sandbox,
                    exec: cmd.id,
                    connections: 0,
                    bytes: 0,
                };
                let result = orion_net_broker::get(p, input, *limit, end, &mut m);
                eprintln!(
                    "network {} {} connections={} bytes={}",
                    m.sandbox, m.exec, m.connections, m.bytes
                );
                result?
            }
            Grant::Tool => self.tools.run(p, input, *limit, end)?,
            Grant::Secret if input == "revoke" => {
                self.provider.revoke();
                std::fs::File::create(self.dir.join("revoked"))
                    .and_then(|f| f.sync_all())
                    .map_err(|_| Code::OutcomeUnknown)?;
                crate::store::sync(&self.dir)?;
                String::new()
            }
            Grant::Secret => {
                let op: Sign = serde_json::from_str(input).map_err(|_| Code::InvalidArgument)?;
                hex::encode(self.provider.sign(&op.reference, &op.message)?)
            }
            _ => return Err(Code::Forbidden),
        };
        if out.len() > *limit || serde_json::to_vec(&out).map_err(|_| Code::Internal)?.len() > 6144
        {
            return Err(Code::ResourceExhausted);
        }
        if Instant::now() >= end {
            return Err(Code::OutcomeUnknown);
        }
        if matches!(grant, Grant::Read | Grant::Write) {
            let m = &self.files.usage;
            eprintln!(
                "files {} {} operations={} read={} written={}",
                cmd.lease.sandbox, cmd.id, m.operations, m.read, m.written
            );
        }
        Ok(out)
    }
}
