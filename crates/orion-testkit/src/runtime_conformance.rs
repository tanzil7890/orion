use orion_domain::*;
use orion_errors::Code;
use orion_runtime_api::*;
pub fn context() -> Context {
    Context {
        scope: Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        },
        sandbox: SandboxId::generate(),
        generation: Generation::FIRST,
        fence: Fence::FIRST,
        now: 10,
        deadline: 110,
        cancelled: false,
    }
}
pub fn base(b: &mut impl Backend) {
    let c = context();
    assert_eq!(b.inspect(c), Err(Code::NotFound));
    b.create(c).unwrap();
    b.create(c).unwrap();
    assert_eq!(b.inspect(c), Ok(Phase::Ready));
    assert_eq!(
        b.terminate(Context {
            fence: Fence::new(2).unwrap(),
            ..c
        }),
        Err(Code::StaleFence)
    );
    assert_eq!(
        b.terminate(Context { deadline: 10, ..c }),
        Err(Code::DeadlineExceeded)
    );
    assert_eq!(
        b.terminate(Context {
            cancelled: true,
            ..c
        }),
        Err(Code::Cancelled)
    );
    assert_eq!(b.inspect(c), Ok(Phase::Ready));
    b.terminate(c).unwrap();
    b.terminate(c).unwrap();
    assert_eq!(b.inspect(c), Err(Code::NotFound));
}
pub fn component(b: &mut impl Backend) {
    let c = context();
    b.create(c).unwrap();
    let exec = |b: &mut dyn Backend, c, s| b.exec(c, Execution::Component(s), 100).unwrap();
    assert_eq!(exec(b, c, "fixture").stdout, b"first\nsecond\n");
    assert_eq!(
        b.exec(c, Execution::Component("fixture"), 4),
        Err(Code::ResourceExhausted)
    );
    assert_eq!(exec(b, c, "fail").exit_code, 1);
    assert_eq!(exec(b, c, "increment").stdout, b"1");
    let other = Context {
        sandbox: SandboxId::generate(),
        ..c
    };
    if b.registration()
        .capabilities
        .contains(&Capability::TemplateClone)
    {
        b.clone_template(c, other).unwrap();
        assert_eq!(exec(b, other, "read").stdout, b"0");
        assert_eq!(exec(b, c, "read").stdout, b"1");
        b.terminate(other).unwrap();
    }
    if b.registration()
        .capabilities
        .contains(&Capability::TemplateRewind)
    {
        b.rewind(c).unwrap();
        assert_eq!(exec(b, c, "read").stdout, b"0");
    }
    b.terminate(c).unwrap();
}
