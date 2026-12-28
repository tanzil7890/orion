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
    let kvm_access = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok();
    let clock_ok = clock_healthy();
    let namespaces = ["mnt", "net", "pid", "user", "ipc"]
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
    if !kvm_access {
        blockers.push("no_kvm_access");
    }
    if !clock_ok {
        blockers.push("unhealthy_clock");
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
        "clock_healthy":clock_ok,"kvm_open":kvm_access,"kvm_device_present":kvm,"cgroup_v2_present":controllers.is_some(),"missing_controllers":missing,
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

fn clock_healthy() -> bool {
    use std::time::{Duration, Instant, SystemTime};
    let wall = SystemTime::now();
    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(2));
    let delta = start.elapsed();
    delta >= Duration::from_millis(1)
        && wall
            .elapsed()
            .is_ok_and(|d| d.abs_diff(delta) < Duration::from_millis(100))
}

#[cfg(all(target_os = "linux", feature = "dev-fake"))]
pub fn fixture_preflight() -> std::io::Result<()> {
    use std::{
        fs::{File, OpenOptions, remove_file},
        io::{Error, Write},
    };
    let report = assessment();
    for blocker in report["blockers"]
        .as_array()
        .ok_or(Error::other("assessment failed"))?
    {
        if !matches!(
            blocker.as_str(),
            Some(
                "missing_kvm_device"
                    | "no_kvm_access"
                    | "unqualified_guest_runtime"
                    | "unverified_isolation_policy"
                    | "unverified_resource_accounting"
            )
        ) {
            return Err(Error::other(format!("host refused {blocker}")));
        }
    }
    // Exercise the same exclusive, synced filesystem operations used for recovery.
    let path = format!(".orion/probe-{}", orion_domain::RequestId::generate());
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    remove_file(&path)?;
    file.write_all(b"probe")?;
    file.sync_all()?;
    File::open(".orion")?.sync_all()
}
