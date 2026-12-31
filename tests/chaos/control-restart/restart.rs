//! Crash both the controller and agent after a bounded child starts but
//! before its receipt reaches PostgreSQL. Rebuild from durable state alone.
use super::*;
use std::{
    env,
    path::PathBuf,
    process::{self, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Crash(Agent<worker::Worker>);
impl Endpoint for Crash {
    fn offer(&mut self, s: Scope, l: Lease, request: RequestId) -> Result<Vec<u8>> {
        self.0.offer(s, l, request)
    }
    fn deliver(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        self.0.apply(command)?;
        process::exit(87);
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn recover_live_effect_and_then_reclaim_after_independent_expiry() -> Result<()> {
    const CHILD: &str = "ORION_TEST_CRASH_AFTER_ACTIVATION";
    if env::var_os(CHILD).is_some() {
        // Test identities and throwaway credentials travel through a private
        // pipe. The independent child receives neither the keys nor PG access.
        type Setup = (
            uuid::Uuid,
            Scope,
            PathBuf,
            Node,
            Vec<u8>,
            Vec<u8>,
            OperationId,
        );
        let (id, scope, path, node, key, controller, op): Setup =
            serde_json::from_reader(std::io::stdin()).unwrap();
        let db = Fixture {
            scope,
            name: format!("test_{}", id.simple()),
        };
        let control = Signer::from_pkcs8(&controller)?;
        let public = Signer::from_pkcs8(&key)?.public();
        let mut agent = Agent::open(
            &path.join("journal"),
            node.clone(),
            control.public(),
            Signer::from_pkcs8(&key)?,
            worker::new(&path),
        )?;
        let mut owner = db.owner();
        let challenge = nodes::challenge(&mut owner, node.id)?;
        nodes::heartbeat(&mut owner, public, &agent.report(challenge, |_| true)?)?;
        drop(owner);
        step(&db.scheduler(1), &control, scope, op, &mut Crash(agent))?;
        unreachable!("child did not exit at delivery")
    }
    let mut lab = Lab::new()?;
    let db = &lab.db;
    let control = signer();
    lab.control = Signer::from_pkcs8(&control)?;
    let db_id = uuid::Uuid::parse_str(db.name.strip_prefix("test_").unwrap()).unwrap();
    let mut child = process::Command::new(env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "restart::recover_live_effect_and_then_reclaim_after_independent_expiry",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    serde_json::to_writer(
        child.stdin.take().unwrap(),
        &(
            db_id,
            db.scope,
            lab.work.path(),
            &lab.node,
            &lab.key,
            control,
            lab.op.id,
        ),
    )
    .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(87));
    lab.check(Phase::Starting, State::Running, None, 1)?;
    let original = lab.lease()?;
    let mut restarted = Local(lab.agent(worker::new(lab.work.path()))?);
    let pool = db.scheduler(1);
    // An outstanding ticket blocks competing attempts until it times out.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let jobs = pool.transaction(db.scope, |r| r.activations(None, 4))?;
        if !jobs.is_empty() {
            assert_eq!(jobs, [lab.op.id]);
            assert_eq!(
                step(&pool, &lab.control, db.scope, jobs[0], &mut restarted)?,
                Outcome::Ready
            );
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(lab.lease()?, original);
    lab.check(Phase::Ready, State::Succeeded, None, 1)?;
    let history = pool.transaction(db.scope, |r| r.history(lab.op.id, 0, 8))?;
    assert_eq!(
        history
            .iter()
            .filter(|e| e.reason == Reason::Dispatch)
            .count(),
        1
    );
    drop(restarted);
    worker::new(lab.work.path()).wait_for_exit()?;
    // A lost heartbeat alone must not hand the slot to another writer.
    assert_eq!(pool.transaction(db.scope, |r| r.reap_one())?, None);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(id) = pool.transaction(db.scope, |r| r.reap_one())? {
            assert_eq!(id, lab.op.id);
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(80));
    }
    assert_eq!(lab.lease(), Err(Code::StaleFence));
    lab.check(Phase::Failed, State::Succeeded, None, 0)?;
    Ok(())
}
