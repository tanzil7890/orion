//! Called by the trusted qualification supervisor under a live publication pin.
use orion_cas::{Cas, Limits};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use orion_image::{MAX_ENVELOPE, MAX_GUEST, MAX_WARM};
use orion_node::template::{Approval, Bundle, admit};
use rustix::fs::{self, Mode, OFlags as F};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

fn load(name: &str, max: u64) -> Result<Vec<u8>> {
    let path = Path::new("target/flash").join(name);
    let file = File::from(
        fs::open(
            &path,
            F::RDONLY | F::NOFOLLOW | F::CLOEXEC | F::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| Code::Unavailable)?,
    );
    let m = file.metadata().map_err(|_| Code::Unavailable)?;
    if !m.is_file() || !(1..=max).contains(&m.len()) {
        return Err(Code::InvalidArgument);
    }
    let mut bytes = Vec::new();
    file.take(m.len() + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Code::Unavailable)?;
    if bytes.len() as u64 != m.len() {
        return Err(Code::Forbidden);
    }
    Ok(bytes)
}
fn main() -> Result<()> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        || rustix::process::geteuid().is_root()
        || env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
    {
        return Err(Code::Forbidden);
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let [org, project, revision, public] = args.as_slice() else {
        return Err(Code::InvalidArgument);
    };
    let scope = Scope {
        org: org.parse()?,
        project: project.parse()?,
    };
    let mut public_key = [0; 32];
    hex::decode_to_slice(public, &mut public_key).map_err(|_| Code::InvalidArgument)?;
    let approval = Approval {
        scope,
        revision: revision.parse()?,
        public_key,
    };
    let reports = [
        "sbom.json",
        "provenance.json",
        "vulnerabilities.json",
        "compatibility.json",
    ]
    .into_iter()
    .map(|name| load(name, 512 * 1024))
    .collect::<Result<Vec<_>>>()?;
    let cas = Cas::open(
        Path::new("target/flash/template-cache"),
        scope,
        Limits {
            max_bytes: MAX_GUEST + MAX_WARM,
            max_objects: 2,
            reserve_bytes: 128 * 1024 * 1024,
        },
    )?;
    let data = admit(
        &cas,
        &approval,
        Bundle {
            envelope: &load("template.json", MAX_ENVELOPE as u64)?,
            guest: &load("guest.elf", MAX_GUEST)?,
            warm: &load("warm.snapshot", MAX_WARM)?,
            reports: std::array::from_fn(|i| reports[i].as_slice()),
        },
    )?;
    io::stdout()
        .lock()
        .write_all(data.snapshot())
        .map_err(|_| Code::Unavailable)
}
