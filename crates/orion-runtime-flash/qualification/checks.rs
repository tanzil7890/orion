use super::runtime::Flash;
use orion_errors::{Code, Result};
use orion_runtime_api::*;
use orion_testkit::runtime_conformance::{base, component, context};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
pub fn run() -> Result<()> {
    let mut runtime = Flash::load()?;
    base(&mut runtime);
    component(&mut runtime);
    println!("PASS Flash backend base and component contracts");
    let c = context();
    runtime.create(c)?;
    let call = |b: &mut Flash, name: &str| b.exec(c, Execution::Component(name), 256);
    assert_eq!(call(&mut runtime, "echo:hello")?.stdout, b"hello");
    assert_eq!(call(&mut runtime, "echo:"), Err(Code::InvalidArgument));
    assert_eq!(call(&mut runtime, "flood"), Err(Code::ResourceExhausted));
    assert_eq!(call(&mut runtime, "fail")?.stderr, b"component failed\n");
    assert_eq!(runtime.hibernate(c), Err(Code::UnsupportedCapability));
    assert_eq!(runtime.restore(c), Err(Code::UnsupportedCapability));
    assert_eq!(
        runtime.exec(c, Execution::Process(&[]), 100),
        Err(Code::UnsupportedCapability)
    );
    let other = Context {
        sandbox: context().sandbox,
        ..c
    };
    runtime.clone_template(c, other)?;
    let a = call(&mut runtime, "identity")?.stdout;
    let b = runtime
        .exec(other, Execution::Component("identity"), 128)?
        .stdout;
    runtime.rewind(c)?;
    let d = call(&mut runtime, "identity")?.stdout;
    for (x, y) in [(&a, &b), (&a, &d), (&b, &d)] {
        assert_ne!(x[..16], y[..16]);
        assert_ne!(x[16..], y[16..]);
    }
    runtime.terminate(other)?;
    println!("PASS clean clones, reseed, output budget and unsupported capabilities");
    let module =
        "0061736d0100000001070160027f7f017f030201000707010372756e00000a09010700200020016a0b";
    assert_eq!(call(&mut runtime, "increment")?.stdout, b"1");
    assert_eq!(runtime.module(c, module, 41, 32)?.stdout, b"42");
    assert_eq!(runtime.module(c, "0000000000000000", 41, 32)?.exit_code, 1);
    println!("PASS customer Wasm, state and malformed module refusal");
    let blob = runtime.checkpoint(c)?;
    println!("PASS persisted guest size {}", blob.len());
    runtime.terminate(c)?;
    runtime.resume(c, &blob)?;
    assert_eq!(call(&mut runtime, "read")?.stdout, b"1");
    assert_ne!(call(&mut runtime, "identity")?.stdout, d);
    println!("PASS persisted snapshot, guest reconstruction and fresh identity");
    assert_eq!(call(&mut runtime, "trap"), Err(Code::Internal));
    runtime.create(c)?;
    assert_eq!(call(&mut runtime, "spin"), Err(Code::DeadlineExceeded));
    runtime.create(c)?;
    let now = Instant::now();
    runtime.cancelled = Some(Arc::new(move || now.elapsed() >= Duration::from_millis(10)));
    assert_eq!(call(&mut runtime, "spin"), Err(Code::Cancelled));
    assert_eq!(runtime.inspect(c), Err(Code::NotFound));
    println!("PASS trap, interrupt deadline, cancellation and retirement");
    Ok(())
}
