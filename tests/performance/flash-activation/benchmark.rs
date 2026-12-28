//! Hardware qualification, linked only into the isolated native binary.
use super::runtime::Flash;
use orion_errors::{Code, Result};
use orion_runtime_api::*;
use orion_testkit::runtime_conformance::context;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, time::Instant};
const N: usize = 7000;
fn distribution(mut ns: Vec<u64>) -> Value {
    ns.sort_unstable();
    let q = |p: usize| ns[(ns.len() * p).div_ceil(100) - 1];
    json!([q(50), q(95), q(99)])
}
fn ns(start: Instant) -> u64 {
    start.elapsed().as_nanos() as u64
}
fn process_ns() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}
fn usage() -> (usize, u64) {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let rss = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    (fs::read_dir("/proc/self/fd").unwrap().count(), rss)
}
fn call(b: &mut Flash, c: Context, name: &str) -> Result<Vec<u8>> {
    let result = b.exec(c, Execution::Component(name), 128)?;
    assert_eq!(result.exit_code, 0);
    assert!(result.stderr.is_empty());
    Ok(result.stdout)
}
pub fn run() -> Result<()> {
    let mut boot = Vec::new();
    let mut disk = Vec::new();
    for _ in 0..101 {
        let start = Instant::now();
        let bytes = fs::read("/image").map_err(|_| Code::Unavailable)?;
        if bytes != include_bytes!(env!("ORION_GUEST")).as_slice() {
            return Err(Code::IncompatibleTemplate);
        }
        disk.push(ns(start));
        let start = Instant::now();
        let instance = Flash::load()?;
        boot.push(ns(start));
        drop(instance);
    }
    println!(
        "ORION_LOAD {}",
        json!({"samples":101,"first_load_ns":boot[0],"cached_read_verify_ns":distribution(disk),"load_snapshot_ns":distribution(boot)})
    );
    let mut b = Flash::load()?;
    let mut nonces = HashSet::with_capacity(N * 6);
    let mut samples = HashSet::with_capacity(N * 6);
    for _ in 0..64 {
        let c = context();
        b.create(c)?;
        call(&mut b, c, "increment")?;
        b.rewind(c)?;
        b.terminate(c)?;
    }
    let (fds, rss) = usage();
    for batch in 1..=3 {
        let mut clone = Vec::with_capacity(N);
        let mut first = Vec::with_capacity(N);
        let mut restore = Vec::with_capacity(N);
        let mut terminate = Vec::with_capacity(N);
        let mut cpu = Vec::with_capacity(N);
        for _ in 0..N {
            let c = Context {
                deadline: 1010,
                ..context()
            };
            let t = Instant::now();
            b.create(c)?;
            clone.push(ns(t));
            let t = Instant::now();
            let n = call(&mut b, c, "increment")?;
            first.push(ns(t));
            assert_eq!(n, b"1");
            let a = call(&mut b, c, "identity")?;
            let t = Instant::now();
            b.rewind(c)?;
            restore.push(ns(t));
            assert_eq!(call(&mut b, c, "read")?, b"0");
            let d = call(&mut b, c, "identity")?;
            for id in [a, d] {
                assert_eq!(id.len(), 32);
                assert!(nonces.insert(<[u8; 16]>::try_from(&id[..16]).unwrap()));
                assert!(samples.insert(<[u8; 16]>::try_from(&id[16..]).unwrap()));
            }
            let cpu_start = process_ns();
            let t = Instant::now();
            b.terminate(c)?;
            terminate.push(ns(t));
            cpu.push(process_ns().saturating_sub(cpu_start));
            assert_eq!(b.inspect(c), Err(Code::NotFound));
        }
        let (open, current) = usage();
        println!(
            "ORION_BATCH {}",
            json!({"batch":batch,"n":N,"clone_ns":distribution(clone),
            "first_exec_ns":distribution(first),"rewind_ns":distribution(restore),
            "terminate_ns":distribution(terminate),"terminate_cpu_ns":distribution(cpu),"fds":[fds,open],"rss_kib":[rss,current]})
        );
        assert_eq!(open, fds);
        assert!(current <= rss + 16384);
    }
    println!("PASS 21000 stateful create, exec, rewind, reseed, terminate cycles");
    Ok(())
}
