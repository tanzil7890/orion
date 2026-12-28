use serde_json::{Value, json};
use std::{path::Path, process::ExitCode};

fn assessment() -> Value {
    let controllers = std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").ok();
    let available: Vec<_> = controllers
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let missing: Vec<_> = ["cpu", "memory", "pids", "io"]
        .into_iter()
        .filter(|c| !available.contains(c))
        .collect();
    let kvm = Path::new("/dev/kvm").exists();
    let namespaces = ["mnt", "net", "pid", "user"]
        .iter()
        .all(|n| std::fs::read_link(format!("/proc/self/ns/{n}")).is_ok());
    #[cfg(target_os = "linux")]
    let disk = rustix::fs::statvfs(".")
        .ok()
        .and_then(|s| s.f_bavail.checked_mul(s.f_frsize));
    #[cfg(not(target_os = "linux"))]
    let disk: Option<u64> = None;
    let mut blockers = vec![
        "unqualified_guest_runtime",
        "unverified_isolation_policy",
        "unverified_resource_accounting",
    ];
    if !kvm {
        blockers.push("missing_kvm_device")
    }
    if !missing.is_empty() {
        blockers.push("missing_controllers")
    }
    if !namespaces {
        blockers.push("missing_namespace_handles")
    }
    if disk.is_none_or(|v| v < 1024 * 1024 * 1024) {
        blockers.push("insufficient_or_unknown_free_space")
    }
    json!({"architecture":std::env::consts::ARCH,"system":std::env::consts::OS,
        "kvm_device_present":kvm,"cgroup_v2_present":controllers.is_some(),"missing_controllers":missing,
        "namespace_handles_present":namespaces,"available_disk_bytes":disk,
        "admitted":blockers.is_empty(),"blockers":blockers})
}

/// Presence is diagnostic. A file probe can never qualify real guest execution.
pub fn doctor() -> ExitCode {
    let report = assessment();
    println!("{report}");
    ExitCode::FAILURE
}

#[test]
fn unqualified_host_is_never_admitted() {
    let report = assessment();
    assert_eq!(report["admitted"], false);
    assert!(
        report["blockers"]
            .as_array()
            .unwrap()
            .contains(&json!("unverified_isolation_policy"))
    );
}
