use serde_json::json;
use std::{path::Path, process::ExitCode};

/// Diagnostic only. No production path may be enabled from a set of file probes.
pub fn doctor() -> ExitCode {
    let cgroup = Path::new("/sys/fs/cgroup/cgroup.controllers").exists();
    let kvm = Path::new("/dev/kvm").exists();
    let namespaces = ["mnt", "net", "pid", "user"]
        .iter()
        .all(|n| std::fs::read_link(format!("/proc/self/ns/{n}")).is_ok());
    println!(
        "{}",
        json!({"architecture":std::env::consts::ARCH,"system":std::env::consts::OS,
        "kvm_device_present":kvm,"cgroup_v2_present":cgroup,"namespace_handles_present":namespaces,
        "admitted":false,"reason":"hardware_isolation_unqualified"})
    );
    ExitCode::FAILURE
}
