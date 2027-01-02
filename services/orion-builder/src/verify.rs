//! The trusted supervisor collects evidence independently of worker stdout.
//! Reject stale results, a different target, missing controls or failed scans.
use orion_artifacts::Digest;
use orion_errors::{Code, Result};
use orion_image::Manifest;
use serde_json::{Value, json};

pub(crate) fn evidence(
    m: &Manifest,
    commit: &str,
    host: Digest,
    inventory: &Value,
    audit: &Value,
    checks: &Value,
    origin: &Value,
) -> Result<()> {
    let guest = m.image.component.digest();
    let snapshot = m.snapshot.digest();
    let upstream = include_str!("../../../third_party/upstreams.lock")
        .lines()
        .find_map(|line| line.strip_prefix("commit = \"")?.strip_suffix('"'))
        .ok_or(Code::Internal)?;
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || *origin
            != json!({"version":1,"guest":guest,"snapshot":snapshot,"host":host,
           "source":m.image.source,"guest_lock":m.image.guest_lock,"host_lock":m.image.host_lock,
           "upstreams":m.image.upstreams,"revision":commit,"toolchain":"1.95.0",
           "upstream_commit":upstream,"adapter":m.profile.adapter,"sbom":m.evidence.sbom,
           "vulnerabilities":m.evidence.vulnerabilities,"compatibility":m.evidence.compatibility})
        || *checks
            != json!({"version":1,"guest":guest,"snapshot":snapshot,"backend":m.profile.backend,
            "abi":m.profile.abi,"architecture":m.profile.architecture,"hardware":"kvm","hermetic":true,
            "memory_scan":true,"clean_clones":true,"fresh_identities":true,"altered_input_refused":true})
    {
        return Err(Code::IncompatibleTemplate);
    }
    let role = |name: &str, target: &str, lock: Digest| -> Result<Value> {
        let warnings = audit[name]["warnings"]
            .as_u64()
            .ok_or(Code::InvalidArgument)?;
        Ok(
            json!({"target":target,"lock":lock,"errors":0,"advisory_warnings":0,"warnings":warnings}),
        )
    };
    if *audit
        != json!({"version":1,"scanner":"cargo-deny 0.22.3","scope":"locked-cargo-graphs",
          "policy":Digest::of(include_bytes!("../../../deny.toml")),
          "guest":role("guest","x86_64-unknown-none",m.image.guest_lock)?,
          "host":role("host","x86_64-unknown-linux-gnu",m.image.host_lock)?})
    {
        return Err(Code::Forbidden);
    }
    // Manifest validation pins every byte of the reviewed dependency graph.
    if inventory["bomFormat"] != "CycloneDX"
        || inventory["specVersion"] != "1.6"
        || inventory["version"] != 1
    {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(())
}
