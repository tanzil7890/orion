//! One-shot qualification signer. No private key crosses a process boundary.
use orion_artifacts::Digest;
use orion_domain::Scope;
use orion_errors::{Code, Result};
use orion_image::{MAX_ENVELOPE, sign, verify};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{env, fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| Code::Conflict)?;
    out.write_all(bytes)
        .and_then(|()| out.sync_all())
        .map_err(|_| Code::Unavailable)
}

fn publish() -> Result<()> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        || rustix::process::geteuid().is_root()
        || env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
    {
        return Err(Code::Forbidden);
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let [org, project, name, sequence, commit, host] = args.as_slice() else {
        return Err(Code::InvalidArgument);
    };
    let scope = Scope {
        org: org.parse()?,
        project: project.parse()?,
    };
    let host: Digest = host.parse()?;
    let root = Path::new("target/flash");
    let expected = orion_builder::assemble(
        root,
        scope,
        name,
        sequence.parse().map_err(|_| Code::InvalidArgument)?,
        commit,
        host,
    )?;
    let candidate = orion_builder::read(&root.join("candidate.json"), MAX_ENVELOPE as u64)?;
    if serde_json::to_vec(&expected).map_err(|_| Code::Internal)? != candidate {
        return Err(Code::IncompatibleTemplate);
    }
    let private =
        Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| Code::Unavailable)?;
    let issuer = Ed25519KeyPair::from_pkcs8(private.as_ref()).map_err(|_| Code::Unavailable)?;
    let key = issuer
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| Code::Internal)?;
    let envelope = sign(expected, &issuer)?;
    let v = verify(&envelope, &key, scope)?;
    write(&root.join("public.hex"), hex::encode(key).as_bytes())?;
    write(&root.join("template.json"), &envelope)?;
    println!("{}", v.revision());
    Ok(())
}

fn main() -> Result<()> {
    publish()
}
