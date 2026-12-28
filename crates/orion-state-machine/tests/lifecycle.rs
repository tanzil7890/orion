use orion_domain::*;
use orion_errors::Code;
use orion_state_machine::*;
fn step(s: &Lifecycle, p: Phase) -> Lifecycle {
    s.observe(s.metadata.generation, s.fence, p, 2).unwrap()
}
#[test]
fn stale_writer_and_deletion_win() {
    let initial = Lifecycle::new(SandboxId::generate(), 1);
    assert_eq!(
        initial.observe(Generation::FIRST, Fence::new(2).unwrap(), Phase::Placing, 1),
        Err(Code::StaleFence)
    );
    assert_eq!(
        initial.observe(Generation::FIRST, Fence::FIRST, Phase::Ready, 1),
        Err(Code::Conflict)
    );
    let s = step(&step(&initial, Phase::Placing), Phase::Starting);
    assert_eq!(
        s.request(Kind::Delete, ResourceVersion::FIRST, 3),
        Err(Code::PreconditionFailed)
    );
    let d = s
        .request(Kind::Delete, s.metadata.resource_version, 3)
        .unwrap();
    assert_eq!(
        d.observe(s.metadata.generation, s.fence, Phase::Ready, 4),
        Err(Code::StaleFence)
    );
    assert_eq!(
        d.observe(d.metadata.generation, d.fence, Phase::Ready, 4),
        Err(Code::Conflict)
    );
    let terminal = step(&step(&d, Phase::Deleting), Phase::Deleted);
    assert_eq!(terminal.metadata.deleted_at, Some(3));
    assert_eq!(step(&terminal, Phase::Deleted), terminal);
}
#[test]
fn repair_and_restore() {
    let s = Lifecycle::new(SandboxId::generate(), 0);
    let failed = s
        .fail(s.metadata.generation, s.fence, Code::Unavailable, 1)
        .unwrap();
    let ready = step(&step(&failed, Phase::Starting), Phase::Ready);
    let h = ready
        .request(Kind::Hibernate, ready.metadata.resource_version, 3)
        .unwrap();
    let h = step(&step(&h, Phase::Hibernating), Phase::Hibernated);
    let r = h
        .request(Kind::Resume, h.metadata.resource_version, 5)
        .unwrap();
    assert_eq!(
        step(&step(&r, Phase::Resuming), Phase::Ready).status.phase,
        Phase::Ready
    );
}
#[test]
fn cancellation_boundary_and_terminal_states() {
    let op = Operation::pending(
        OperationId::generate(),
        SandboxId::generate(),
        Kind::Create,
        1,
    );
    let cancelled = advance(&op, Event::Cancel, 2).unwrap();
    assert_eq!(cancelled.state, State::Cancelled);
    let dispatched = advance(&op, Event::Dispatch, 2).unwrap();
    let unknown = advance(&dispatched, Event::Cancel, 3).unwrap();
    assert_eq!(unknown.error, Some(Code::OutcomeUnknown));
    assert_eq!(unknown.state, State::Running);
    for terminal in [
        cancelled,
        advance(&unknown, Event::Success, 4).unwrap(),
        advance(&unknown, Event::Failure(Code::Unavailable), 4).unwrap(),
    ] {
        for e in [
            Event::Dispatch,
            Event::Cancel,
            Event::Uncertain,
            Event::Success,
            Event::Failure(Code::Internal),
        ] {
            assert_eq!(advance(&terminal, e, 5), Err(Code::Conflict));
        }
    }
}
