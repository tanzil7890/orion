//! Disposable Linux qualification only. No tenant, signer, broker or build
//! inputs enter this VM. The only executable is the embedded pinned guest.
use super::{build, image, runtime::Flash};
use engine::SandboxBuilder;
use orion_errors::{Code, Result};
use orion_protocol::flash::MAX_IMAGE;
use orion_runtime_api::{Backend, Context, Execution};
use orion_testkit::runtime_conformance::context;
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

// Detection is defense in depth. Keep build and tenant credentials out of
// the capture service altogether. Never log matching bytes or guest output.
fn clean(bytes: &[u8]) -> bool {
    const MARKERS: &[&[u8]] = &[
        b"PRIVATE KEY-----",
        b"Authorization: Bearer ",
        b"ORION__CONTROL__TOKEN=",
        b"ORION__CONTROL__PROJECT_ID=",
        b"AWS_SECRET_ACCESS_KEY=",
        b"GH_TOKEN=",
        b"github_pat_",
        b"orion-test-tenant-canary",
    ];
    !bytes.is_empty()
        && MARKERS
            .iter()
            .all(|marker| !bytes.windows(marker.len()).any(|window| window == *marker))
}

fn capture() -> Result<Vec<u8>> {
    let elf = include_bytes!(env!("ORION_GUEST"));
    if !clean(elf) {
        return Err(Code::Forbidden);
    }
    let builder = SandboxBuilder::from_bytes(elf.to_vec());
    let size = builder
        .shared_mem_size()
        .map_err(|_| Code::IncompatibleTemplate)?;
    if !(1..=64 * 1024 * 1024).contains(&size) {
        return Err(Code::ResourceExhausted);
    }
    let mut vm = build(builder).map_err(|_| Code::Unavailable)?;
    // A fresh, initialized Flash v2 guest must refuse reads and identity
    // probes until seeded. No request containing a tenant payload is sent.
    for op in [2_u8, 6] {
        let reply = vm
            .call::<Vec<u8>>("OrionInvoke", vec![1, op, 0])
            .map_err(|_| Code::IncompatibleTemplate)?;
        if !reply.is_empty() {
            return Err(Code::Forbidden);
        }
    }
    // The pinned SDK calls this hook before copying memory into a snapshot.
    // This binary has one shared region starting at the SDK's documented
    // physical address, no extra memory mappings and the default page root.
    let scanned = Arc::new(AtomicBool::new(false));
    let mark = scanned.clone();
    vm.set_pt_root_finder(Box::new(move |memory, scratch, _| {
        let mut shared = vec![0; size];
        memory.read_exact(0x4000, &mut shared)?;
        if !clean(&shared) || !clean(scratch) {
            return Err("unsuitable template memory".into());
        }
        mark.store(true, Ordering::Release);
        Ok(Vec::new())
    }));
    let snapshot = vm.snapshot().map_err(|_| Code::IncompatibleTemplate)?;
    if !scanned.load(Ordering::Acquire) {
        return Err(Code::Forbidden);
    }
    drop(vm);
    image::pack(&snapshot)
}

fn exercise(packed: &[u8]) -> Result<()> {
    if packed.len() > MAX_IMAGE || !clean(packed) {
        return Err(Code::Forbidden);
    }
    let snapshot = image::unpack(packed)?;
    let mut flash = Flash::from_template(Arc::new(snapshot));
    let a = context();
    let b = Context {
        sandbox: context().sandbox,
        ..a
    };
    flash.create(a)?;
    let call = |vm: &mut Flash, owner, op| {
        let response = vm.exec(owner, Execution::Component(op), 256)?;
        if response.exit_code != 0 || !response.stderr.is_empty() {
            return Err(Code::IncompatibleTemplate);
        }
        Ok(response.stdout)
    };
    if call(&mut flash, a, "read")? != b"0" || call(&mut flash, a, "increment")? != b"1" {
        return Err(Code::IncompatibleTemplate);
    }
    flash.clone_template(a, b)?;
    let first = call(&mut flash, a, "identity")?;
    let second = call(&mut flash, b, "identity")?;
    if first.len() != 32
        || second.len() != 32
        || first[..16] == second[..16]
        || first[16..] == second[16..]
        || call(&mut flash, b, "read")? != b"0"
        || call(&mut flash, a, "read")? != b"1"
    {
        return Err(Code::IncompatibleTemplate);
    }
    flash.terminate(b)?;
    flash.terminate(a)
}

// Only the exact bytes from this boot's trusted capture are eligible for
// this test, even if an operator accidentally pipes the wrong file. Never
// give the SDK a caller-selected snapshot or a command-line path.
fn admitted(mut input: impl Read, mut expected: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(MAX_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Code::Unavailable)?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE {
        return Err(Code::InvalidArgument);
    }
    let mut buf = [0; 8192];
    for chunk in bytes.chunks(buf.len()) {
        expected
            .read_exact(&mut buf[..chunk.len()])
            .map_err(|_| Code::Forbidden)?;
        if chunk != &buf[..chunk.len()] {
            return Err(Code::Forbidden);
        }
    }
    if expected.read(&mut buf).ok() != Some(0) {
        return Err(Code::Forbidden);
    }
    Ok(bytes)
}

pub(super) fn run(mode: &str) -> Result<()> {
    if std::env::args().len() != 2
        || std::process::id() != 1
        || rustix::process::geteuid().is_root()
    {
        return Err(Code::Forbidden);
    }
    match mode {
        "warm" => {
            let packed = capture()?;
            exercise(&packed)?;
            io::stdout()
                .lock()
                .write_all(&packed)
                .map_err(|_| Code::Unavailable)
        }
        "admitted" => {
            let original = File::open("/warm.reference").map_err(|_| Code::Forbidden)?;
            let meta = original.metadata().map_err(|_| Code::Forbidden)?;
            if !meta.is_file()
                || meta.uid() != 0
                || meta.nlink() != 1
                || meta.mode() & 0o7777 != 0o440
            {
                return Err(Code::Forbidden);
            }
            let packed = admitted(io::stdin().lock(), original)?;
            exercise(&packed)
        }
        _ => Err(Code::Forbidden),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_inputs_and_nonidentical_recaptures_are_refused() {
        assert!(!clean(&[]));
        assert!(clean(include_bytes!(env!("ORION_GUEST"))));
        let mut bytes = vec![0; 8190];
        bytes.extend_from_slice(b"orion-test-tenant-canary");
        assert!(!clean(&bytes));
        assert!(!clean(b"ORION__CONTROL__TOKEN="));
        assert!(admitted(&bytes[..], &bytes[..]).is_ok());
        assert_eq!(admitted(&bytes[..], &bytes[..8192]), Err(Code::Forbidden));
        assert_eq!(admitted(&bytes[..8192], &bytes[..]), Err(Code::Forbidden));
        assert_eq!(admitted(&bytes[..], &[0; 8214][..]), Err(Code::Forbidden));
        assert_eq!(admitted(&[][..], &[][..]), Err(Code::InvalidArgument));
    }
}
