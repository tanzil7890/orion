mod check;
use std::{env, path::Path, process::Command};

fn run(bin: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(bin)
        .args(args)
        .status()
        .map_err(|e| format!("{bin}: {e}"))?;
    if !status.success() {
        return Err(format!("{bin} {args:?} failed ({status})"));
    }
    Ok(())
}

fn doctor() -> Result<(), String> {
    for bin in [
        "git",
        "rustc",
        "cargo",
        "rustfmt",
        "cargo-clippy",
        "buf",
        "python3",
        "just",
    ] {
        run(bin, &["--version"])?;
    }
    println!(
        "{} {} | KVM device present: {} | cgroup v2: {}",
        env::consts::OS,
        env::consts::ARCH,
        Path::new("/dev/kvm").exists(),
        Path::new("/sys/fs/cgroup/cgroup.controllers").exists()
    );
    println!("Development only. No hardware, storage or production backend is qualified.");
    Ok(())
}
fn main() -> Result<(), String> {
    env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .map_err(|e| e.to_string())?;
    match env::args().nth(1).as_deref() {
        Some("doctor") => doctor(),
        Some("generate") => run("just", &["generate"]),
        Some("release-check") => run("just", &["release-check"]),
        Some("check") => check::all(),
        _ => Err("usage: xtask doctor | check | generate | release-check".into()),
    }
}
#[test]
fn child_failure_propagates() {
    assert!(run("cargo", &["--invalid-orion-option"]).is_err());
}
