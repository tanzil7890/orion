use orion_errors::{Code, Result};
use std::{
    env,
    io::{self, Write},
    path::Path,
};

pub fn run() -> Result<()> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        || std::process::id() != 1
        || rustix::process::geteuid().is_root()
        || Path::new("/dev/kvm").exists()
        || !Path::new("/orion-build-root").is_file()
    {
        return Err(Code::Forbidden);
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let bytes = match args.as_slice() {
        [mode, reference, arch] if mode == "inspect" => serde_json::to_vec(
            &orion_image::oci::inspect(Path::new("/inputs"), reference, arch)?,
        ),
        [mode, org, project, name, sequence, commit, host] if mode == "assemble" => {
            let scope = orion_domain::Scope {
                org: org.parse()?,
                project: project.parse()?,
            };
            let sequence = sequence.parse().map_err(|_| Code::InvalidArgument)?;
            let manifest = orion_builder::assemble(
                Path::new("/inputs"),
                scope,
                name,
                sequence,
                commit,
                host.parse()?,
            )?;
            serde_json::to_vec(&manifest)
        }
        _ => return Err(Code::InvalidArgument),
    }
    .map_err(|_| Code::Internal)?;
    io::stdout()
        .lock()
        .write_all(&bytes)
        .map_err(|_| Code::Unavailable)
}
