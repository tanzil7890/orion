//! Run the crash case in its own integration binary. During spawn, a child
//! can hold a copy of another thread's locked file description until exec,
//! even with CLOEXEC. Other tests must observe the last close immediately.
#![cfg(unix)]

mod common;
use common::*;
use orion_artifacts::Store;
use orion_cas::Cas;
use orion_errors::Code;
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    process::{self, Command, Stdio},
};

// Stop without unwinding once the store has consumed the first half of B.
struct ExitDuringUpload;
impl Read for ExitDuringUpload {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        process::exit(86)
    }
}

#[test]
fn process_exit_releases_pin_and_abandons_partial_upload() {
    const CHILD: &str = "ORION_CAS_TEST_CHILD";
    let a = descriptor(A);
    let b = descriptor(B);
    if let Some(path) = env::var_os(CHILD) {
        let store = Cas::open(path.as_ref(), tenant(), ONE).unwrap();
        let _pin = store.get(&a).unwrap();
        println!("\npinned");
        io::stdout().flush().unwrap();
        io::stdin().read_exact(&mut [0]).unwrap();
        let mut partial = B[..32].chain(ExitDuringUpload);
        store.put(&b, &mut partial).unwrap();
        panic!("partial upload was published");
    }

    let root = root();
    let store = Cas::open(root.path(), tenant(), ONE).unwrap();
    drop(store.put(&a, &mut &A[..]).unwrap());
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "process_exit_releases_pin_and_abandons_partial_upload",
            "--nocapture",
        ])
        .env(CHILD, root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    assert!(output.lines().any(|line| line.unwrap() == "pinned"));
    let retained = store.evict_to(0);
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(86));
    assert_eq!(retained.unwrap().objects, 1);
    drop(store);

    let reopened = Cas::open(root.path(), tenant(), ONE).unwrap();
    assert_eq!(reopened.get(&b).err(), Some(Code::NotFound));
    check(reopened.get(&a).unwrap(), A);
    assert_eq!(reopened.evict_to(0).unwrap().bytes, 0);
    check(reopened.put(&b, &mut &B[..]).unwrap(), B);
}
