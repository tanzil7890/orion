use orion_domain::*;
use orion_errors::Code;
use orion_runtime_api::*;
use orion_runtime_fake::{Fake, Fault};
use orion_testkit::runtime_conformance::*;

#[test]
fn base_contract() {
    base(&mut Fake::default())
}
#[test]
fn component_contract() {
    component(&mut Fake::default())
}
#[test]
fn failure_boundaries() {
    let mut b = Fake::default();
    let c = context();
    for (fault, err) in [
        (Fault::StaleFence, Code::StaleFence),
        (Fault::Capacity, Code::ResourceExhausted),
        (Fault::Delay(100), Code::DeadlineExceeded),
        (Fault::Crash, Code::Unavailable),
        (Fault::Malformed, Code::Internal),
    ] {
        b.inject(fault);
        assert_eq!(b.create(c), Err(err));
    }
    assert_eq!(b.live_count(), 0);
    b.inject(Fault::LostActivation);
    assert_eq!(b.create(c), Err(Code::OutcomeUnknown));
    assert_eq!(b.inspect(c), Ok(Phase::Ready));
    b.create(c).unwrap();
    assert_eq!(b.live_count(), 1);
    assert_eq!(
        b.exec(c, Execution::Process(&["anything"]), 100),
        Err(Code::UnsupportedCapability)
    );
    assert_eq!(
        b.exec(c, Execution::Component("not_a_fixture"), 100),
        Err(Code::UnsupportedCapability)
    );
    assert_eq!(b.clone_template(c, context()), Err(Code::Forbidden));
}
#[test]
fn checkpoint_scoping_and_stale_fences() {
    let mut b = Fake::default();
    let c = context();
    b.create(c).unwrap();
    b.exec(c, Execution::Component("increment"), 8).unwrap();
    let h = Context {
        generation: c.generation.next().unwrap(),
        ..c
    };
    b.hibernate(h).unwrap();
    assert_eq!(b.inspect(h), Ok(Phase::Hibernated));
    assert_eq!(b.terminate(c), Err(Code::StaleFence));
    assert_eq!(
        b.exec(h, Execution::Component("read"), 8),
        Err(Code::Conflict)
    );
    let r = Context {
        generation: h.generation.next().unwrap(),
        ..h
    };
    b.restore(r).unwrap();
    assert_eq!(
        b.exec(r, Execution::Component("read"), 8).unwrap().stdout,
        b"1"
    );
    b.terminate(r).unwrap();
    assert!(b.create(c).is_err());
}
