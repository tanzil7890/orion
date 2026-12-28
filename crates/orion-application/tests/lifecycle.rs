use orion_application::*;
use orion_domain::*;
use orion_errors::Code;
use orion_runtime_fake::{Fake, Fault};
use orion_testkit::runtime_conformance::context;
fn actor() -> Principal {
    Principal {
        scope: context().scope,
        identity: 1,
    }
}
fn create() -> Mutation {
    Mutation::Create(
        SandboxSpec::new(
            RuntimeProfile::Auto,
            "dev.v1".into(),
            Limits::new(100, 64).unwrap(),
            vec![],
            Labels::new(),
        )
        .unwrap(),
    )
}
const KEY: &str = "example-key-012345";
#[test]
fn delete_before_activation_and_late_replay() {
    let mut store = Control::new(Fake::default());
    let p = actor();
    let op = store.submit(p, KEY, create(), 0).unwrap();
    let del = store
        .submit(
            p,
            KEY,
            Mutation::Change {
                target: op.resource_id,
                version: ResourceVersion::FIRST,
                kind: Kind::Delete,
            },
            1,
        )
        .unwrap();
    assert!(store.reconcile(2, 2).unwrap());
    assert!(store.reconcile(3, 3).unwrap());
    assert_eq!(
        store.operation(p.scope, op.id).unwrap().state,
        State::Cancelled
    );
    assert_eq!(
        store.operation(p.scope, del.id).unwrap().state,
        State::Succeeded
    );
    assert_eq!(store.submit(p, KEY, create(), 4).unwrap().id, op.id);
    assert_eq!(
        store
            .get(p.scope, op.resource_id)
            .unwrap()
            .lifecycle
            .status
            .phase,
        Phase::Deleted
    );
    assert_eq!(store.pending(), 0);
}

#[test]
fn bounded_queue_and_atomic_rejection() {
    let mut store = Control::new(Fake::default());
    let p = actor();
    for i in 0..128 {
        store.submit(p, &format!("{KEY}-{i}"), create(), 0).unwrap();
    }
    assert_eq!(
        store.submit(p, KEY, create(), 0),
        Err(Code::ResourceExhausted)
    );
    store.reconcile(1, 1).unwrap();
    assert_eq!(
        store.submit(p, KEY, create(), 2).unwrap().state,
        State::Pending
    );
    assert_eq!(store.pending(), 128);
}
#[test]
fn inspect_lost_reply_retry_transient_and_surface_capacity() {
    for fault in [
        Fault::Delay(5000),
        Fault::Crash,
        Fault::LostActivation,
        Fault::Capacity,
    ] {
        let mut b = Fake::default();
        b.inject(fault);
        let mut store = Control::new(b);
        let p = actor();
        let op = store.submit(p, KEY, create(), 1).unwrap();
        store.reconcile(2, 2).unwrap();
        let replay = store.submit(p, KEY, create(), 3).unwrap();
        assert_eq!(op.id, replay.id);
        assert_eq!(
            replay.state,
            if matches!(fault, Fault::Capacity) {
                State::Failed
            } else {
                State::Succeeded
            }
        );
        assert_eq!(store.list(p, 10, None, 4).unwrap().items.len(), 1);
        assert_eq!(store.pending(), 0);
    }
}
#[test]
fn server_tokens_bind_scope_limit_and_insertion_boundary() {
    let mut store = Control::new(Fake::default());
    let p = actor();
    let op = store.submit(p, KEY, create(), 0).unwrap();
    let second = store.submit(p, "second-key-123456", create(), 1).unwrap();
    let token = store.list(p, 1, None, 1).unwrap().next_page_token.unwrap();
    let other = actor();
    store.submit(other, KEY, create(), 1).unwrap();
    store.submit(p, "third-key-1234567", create(), 2).unwrap();
    assert!(store.get(other.scope, op.resource_id).is_err());
    assert!(store.operation(other.scope, op.id).is_err());
    assert!(store.list(other, 1, Some(&token), 3).is_err());
    assert!(store.list(p, 2, Some(&token), 3).is_err());
    let page = store.list(p, 1, Some(&token), 3).unwrap();
    assert_eq!(page.items[0].lifecycle.metadata.id, second.resource_id);
    assert!(page.next_page_token.is_none());
    assert!(store.list(p, 1, Some(&token), 300001).is_err());
}
