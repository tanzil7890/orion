//! Process and transaction fault checks. Run via just test-postgres.
#![cfg(unix)]
mod checkpoint;
#[path = "../../integration/postgres/fixture.rs"]
mod fixture;
#[path = "../../integration/postgres/profile.rs"]
mod profile;
mod route;
mod stop;
mod worker;
use fixture::Fixture;
use orion_control::wiring::reconcile::{Endpoint, Reconciler};
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_node::activation::{Agent, Deadline, Runner, Status};
use orion_placement::{Lease, Node, Resources};
use orion_protocol::activation::*;
use orion_store::{Pool, Reason, nodes};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use std::{fs, os::unix::fs::DirBuilderExt};
use tempfile::TempDir;

const SLOT: Resources = Resources {
    cpu_millis: 1000,
    memory_mib: 384,
    disk_mib: 5,
    slots: 1,
};

fn signer() -> Vec<u8> {
    Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .unwrap()
        .as_ref()
        .to_vec()
}

struct Lab {
    db: Fixture,
    node: Node,
    key: Vec<u8>,
    control: Signer,
    work: TempDir,
    op: Operation,
}

impl Lab {
    fn new() -> Result<Self> {
        Self::with_profile(profile::node(SLOT), profile::script())
    }
    fn with_profile(node: Node, spec: SandboxSpec) -> Result<Self> {
        let db = Fixture::new();
        let key = signer();
        nodes::enroll(&mut db.owner(), &node, Signer::from_pkcs8(&key)?.public())?;
        let op = db
            .pool(1)
            .transaction(db.scope, |r| r.create(&spec, [3; 32], 10))?;
        let work = tempfile::tempdir().unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(work.path().join("journal"))
            .unwrap();
        Ok(Self {
            db,
            node,
            key,
            control: Signer::generate()?,
            work,
            op,
        })
    }
    fn agent<R: Runner>(&self, runner: R) -> Result<Agent<R>> {
        let mut agent = Agent::open(
            &self.work.path().join("journal"),
            self.node.clone(),
            self.control.public(),
            Signer::from_pkcs8(&self.key)?,
            runner,
        )?;
        self.refresh(&mut agent, true)?;
        Ok(agent)
    }
    fn refresh<R: Runner>(&self, agent: &mut Agent<R>, healthy: bool) -> Result<()> {
        let owner = &mut self.db.owner();
        let challenge = nodes::challenge(owner, self.node.id)?;
        let report = agent.report(challenge, |_| healthy)?;
        nodes::heartbeat(owner, Signer::from_pkcs8(&self.key)?.public(), &report)
    }
    fn step(&self, endpoint: &mut impl Endpoint) -> Result<Outcome> {
        let pool = self.db.scheduler(1);
        step(&pool, &self.control, self.db.scope, self.op.id, endpoint)
    }
    fn lease(&self) -> Result<Lease> {
        self.db
            .scheduler(1)
            .transaction(self.db.scope, |r| r.assignment(self.op.id))
    }
    fn reserve(&self) -> Result<Lease> {
        self.db.scheduler(1).transaction(self.db.scope, |r| {
            Ok(r.reserve_enrolled(self.op.id, &profile::needs())?.lease)
        })
    }
    fn check(&self, phase: Phase, state: State, error: Option<Code>, slots: i64) -> Result<()> {
        self.db.pool(1).transaction(self.db.scope, |r| {
            assert_eq!(r.get(self.op.resource_id)?.lifecycle.status.phase, phase);
            let op = r.operation(self.op.id)?;
            assert_eq!((op.state, op.error), (state, error));
            Ok(())
        })?;
        assert_eq!(
            self.db
                .owner()
                .query_one("SELECT used_slots FROM orion.placement_nodes", &[])
                .unwrap()
                .get::<_, i64>(0),
            slots
        );
        Ok(())
    }
}

fn step(
    pool: &Pool,
    key: &Signer,
    scope: Scope,
    op: OperationId,
    endpoint: &mut impl Endpoint,
) -> Result<Outcome> {
    Reconciler {
        scheduler: pool,
        control: key,
    }
    .step(scope, op, &profile::needs(), endpoint)
}

struct Local<R>(Agent<R>);
impl<R: Runner> Endpoint for Local<R> {
    fn offer(&mut self, scope: Scope, lease: Lease, request: RequestId) -> Result<Vec<u8>> {
        self.0.offer(scope, lease, request)
    }
    fn deliver(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.0.apply(bytes)
    }
}

// Controlled outcomes at the trusted slot boundary. Process expiry is
// exercised separately below using the independent child.
#[derive(Default)]
struct Slot(Option<(Lease, Deadline)>);
impl Runner for Slot {
    fn start(&mut self, c: &Command, d: Deadline) -> Result<Status> {
        assert!(self.0.is_none(), "duplicate start");
        self.0 = Some((c.lease, d));
        self.inspect(c)
    }
    fn inspect(&mut self, c: &Command) -> Result<Status> {
        match self.0 {
            Some((lease, _)) if lease != c.lease => Err(Code::StaleFence),
            Some((_, d)) if !d.expired() => Ok(Status::Ready(d)),
            _ => Ok(Status::Stopped),
        }
    }
    fn renew(&mut self, c: &Command, d: Deadline) -> Result<Status> {
        if !matches!(self.inspect(c)?, Status::Ready(_)) {
            return Ok(Status::Stopped);
        }
        self.0 = Some((c.lease, d));
        self.inspect(c)
    }
    fn stop(&mut self, c: &Command) -> Result<Status> {
        self.inspect(c)?;
        self.0 = None;
        Ok(Status::Stopped)
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn signed_start_renewal_and_scoped_restart_scan() -> Result<()> {
    let lab = Lab::new()?;
    let db = &lab.db;
    let pool = db.scheduler(1);
    let other = Scope {
        project: ProjectId::generate(),
        ..db.scope
    };
    db.provision(other);
    let scan = |s, after, limit| pool.transaction(s, |r| r.activations(after, limit));
    assert_eq!(scan(db.scope, None, 65), Err(Code::InvalidArgument));
    assert_eq!(scan(db.scope, None, 1)?, [lab.op.id]);
    assert!(scan(db.scope, Some(lab.op.id), 1)?.is_empty());
    assert!(scan(other, None, 1)?.is_empty());
    assert_eq!(
        db.pool(1).transaction(db.scope, |r| r.activations(None, 1)),
        Err(Code::Forbidden)
    );
    let mut node = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    lab.check(Phase::Ready, State::Succeeded, None, 1)?;
    let lease = lab.lease()?;
    assert_eq!(
        pool.transaction(other, |r| r.assignment(lease.operation)),
        Err(Code::NotFound)
    );
    assert_eq!(
        pool.transaction(db.scope, |r| r.renew(lease)),
        Err(Code::Forbidden)
    );
    assert_eq!(
        pool.transaction(db.scope, |r| r.observe_leased(lease, Phase::Ready, 9)),
        Err(Code::Forbidden)
    );
    assert!(scan(db.scope, None, 1)?.is_empty());
    lab.refresh(&mut node.0, true)?;
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    assert_eq!(lab.lease()?, lease);
    let history = pool.transaction(db.scope, |r| r.history(lab.op.id, 0, 10))?;
    assert_eq!(
        history.iter().map(|e| e.reason).collect::<Vec<_>>(),
        [Reason::Pending, Reason::Dispatch, Reason::Success]
    );
    lab.refresh(&mut node.0, false)?;
    assert_eq!(
        nodes::health(&mut db.owner(), lab.node.id)?,
        nodes::Health::Unhealthy
    );
    assert!(lab.step(&mut node).is_err());
    lab.check(Phase::Ready, State::Succeeded, None, 1)?;
    Ok(())
}

fn prepare<R: Runner>(lab: &Lab, agent: &mut Agent<R>, lease: Lease) -> Result<Command> {
    let request = RequestId::generate();
    let offer = agent.offer(lab.db.scope, lease, request)?;
    lab.db.scheduler(1).transaction(lab.db.scope, |r| {
        r.prepare_activation(lease, request, &offer)
    })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn tampering_replay_and_late_callbacks_cannot_publish_readiness() -> Result<()> {
    let lab = Lab::new()?;
    let db = &lab.db;
    let pool = db.scheduler(1);
    let mut agent = lab.agent(Slot::default())?;
    let prior = lab.reserve()?;
    let request = RequestId::generate();
    let offer = agent.offer(db.scope, prior, request)?;
    assert_eq!(
        pool.transaction(db.scope, |r| r.prepare_activation(
            prior,
            RequestId::generate(),
            &offer
        )),
        Err(Code::StaleFence)
    );
    pool.transaction(db.scope, |r| r.release(prior))?;
    let lease = lab.reserve()?;
    assert!(lease.fence > prior.fence);
    assert_eq!(
        pool.transaction(db.scope, |r| r.prepare_activation(lease, request, &offer)),
        Err(Code::StaleFence)
    );
    let cmd = prepare(&lab, &mut agent, lease)?;
    let signed = lab.control.sign(&cmd)?;
    assert_eq!(
        verify::<Receipt>(lab.control.public(), &signed),
        Err(Code::Unauthenticated)
    );
    let ack = agent.apply(&signed)?;
    let accept = |bytes: &[u8]| pool.transaction(db.scope, |r| r.accept_activation(lease, bytes));
    let mut wrong = ack.clone();
    wrong[5] ^= 1;
    assert_eq!(accept(&wrong), Err(Code::Unauthenticated));
    let key = Signer::from_pkcs8(&lab.key)?;
    let mut forged = verify::<Receipt>(key.public(), &ack)?;
    forged.command.budget_ms += 1;
    assert_eq!(accept(&key.sign(&forged)?), Err(Code::StaleFence));
    let sibling = Scope {
        project: ProjectId::generate(),
        ..db.scope
    };
    db.provision(sibling);
    assert_eq!(
        pool.transaction(sibling, |r| r.accept_activation(lease, &ack)),
        Err(Code::NotFound)
    );
    forged.command = cmd;
    forged.command.scope = sibling;
    assert_eq!(accept(&key.sign(&forged)?), Err(Code::Forbidden));
    assert_eq!(
        pool.transaction(db.scope, |r| r.accept_activation(prior, &ack)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(db.scope, |r| r.accept_activation(lease, &ack).and(Err::<
            (),
            _,
        >(
            Code::Cancelled
        ))),
        Err(Code::Cancelled)
    );
    lab.check(Phase::Starting, State::Running, None, 1)?;
    // The database has committed dispatch, but its only receipt is late.
    db.owner()
        .batch_execute(
            "UPDATE orion.sandbox_leases SET pending_until='epoch' WHERE released_at IS NULL",
        )
        .unwrap();
    assert_eq!(accept(&ack), Err(Code::StaleFence));
    let probe = prepare(&lab, &mut agent, lease)?;
    assert_eq!(probe.action, Action::Inspect);
    assert_eq!(accept(&ack), Err(Code::StaleFence));
    let current = agent.apply(&lab.control.sign(&probe)?)?;
    assert_eq!(accept(&current)?, Outcome::Ready);
    assert_eq!(accept(&current), Err(Code::StaleFence));
    lab.check(Phase::Ready, State::Succeeded, None, 1)?;
    Ok(())
}

struct Partition<R> {
    agent: Agent<R>,
    after_effect: bool,
    delayed: Vec<u8>,
}
impl<R: Runner> Endpoint for Partition<R> {
    fn offer(&mut self, s: Scope, l: Lease, request: RequestId) -> Result<Vec<u8>> {
        self.agent.offer(s, l, request)
    }
    fn deliver(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        self.delayed = if self.after_effect {
            self.agent.apply(command)?
        } else {
            command.to_vec()
        };
        Err(Code::Unavailable)
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn partition_before_or_after_start_converges_only_by_inspection() -> Result<()> {
    for after_effect in [false, true] {
        let lab = Lab::new()?;
        let mut peer = Partition {
            agent: lab.agent(Slot::default())?,
            after_effect,
            delayed: vec![],
        };
        assert_eq!(lab.step(&mut peer), Err(Code::OutcomeUnknown));
        lab.check(
            Phase::Starting,
            State::Running,
            Some(Code::OutcomeUnknown),
            1,
        )?;
        let grant = lab.lease()?;
        let mut current = Local(peer.agent);
        let result = lab.step(&mut current)?;
        if after_effect {
            assert_eq!(result, Outcome::Ready);
            lab.check(Phase::Ready, State::Succeeded, None, 1)?;
            assert_eq!(
                lab.db
                    .scheduler(1)
                    .transaction(lab.db.scope, |r| r.accept_activation(grant, &peer.delayed)),
                Err(Code::StaleFence)
            );
        } else {
            assert_eq!(result, Outcome::Stopped);
            assert_eq!(current.0.apply(&peer.delayed), Err(Code::StaleFence));
            lab.check(Phase::Failed, State::Failed, Some(Code::Unavailable), 0)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn renewal_timeout_never_blindly_renews_or_frees_capacity() -> Result<()> {
    let lab = Lab::new()?;
    let mut peer = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut peer)?, Outcome::Ready);
    lab.refresh(&mut peer.0, true)?;
    let mut broken = Partition {
        agent: peer.0,
        after_effect: true,
        delayed: vec![],
    };
    assert_eq!(lab.step(&mut broken), Err(Code::OutcomeUnknown));
    let grant = lab.lease()?;
    let pool = lab.db.scheduler(1);
    let scope = lab.db.scope;
    assert_eq!(
        pool.transaction(scope, |r| r.accept_activation(grant, &broken.delayed)),
        Err(Code::StaleFence)
    );
    let check = prepare(&lab, &mut broken.agent, grant)?;
    assert_eq!(check.action, Action::Inspect);
    let ack = broken.agent.apply(&lab.control.sign(&check)?)?;
    lab.refresh(&mut broken.agent, false)?;
    assert_eq!(
        pool.transaction(scope, |r| r.accept_activation(grant, &ack)),
        Err(Code::Unavailable)
    );
    assert_eq!(pool.transaction(scope, |r| r.reap_one())?, None);
    lab.check(Phase::Ready, State::Succeeded, None, 1)?;
    Ok(())
}

#[path = "restart.rs"]
mod restart;

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn private_socket_authenticates_both_directions_and_bounds_frames() -> Result<()> {
    use orion_control::wiring::reconcile::Peer;
    use orion_protocol::Channel;
    use std::{
        io::Write,
        os::unix::net::UnixStream,
        thread,
        time::{Duration, Instant},
    };
    let lab = Lab::new()?;
    let mut node = lab.agent(Slot::default())?;
    let pair = || {
        let (a, b) = UnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        (
            Peer {
                channel: Channel::new(a, deadline),
                control: &lab.control,
            },
            Channel::new(b, deadline),
        )
    };
    thread::scope(|threads| -> Result<()> {
        let (mut wrong, server) = pair();
        let imposter = Signer::generate()?;
        wrong.control = &imposter;
        let task = threads.spawn(|| node.serve_once(server, |_| panic!("unverified heartbeat")));
        assert_eq!(
            wrong.report(lab.node.id, RequestId::generate()),
            Err(Code::Unavailable)
        );
        assert_eq!(task.join().unwrap(), Err(Code::Unauthenticated));
        Ok(())
    })?;
    let (mut malformed, server) = pair();
    malformed
        .channel
        .write_all(&u32::MAX.to_be_bytes())
        .unwrap();
    assert_eq!(
        node.serve_once(server, |_| true),
        Err(Code::InvalidArgument)
    );
    let mut owner = lab.db.owner();
    let challenge = nodes::challenge(&mut owner, lab.node.id)?;
    thread::scope(|threads| -> Result<()> {
        let (peer, server) = pair();
        let task = threads.spawn(|| node.serve_once(server, |_| true));
        let reply = peer.report(lab.node.id, challenge);
        task.join().unwrap().expect("heartbeat handler");
        let bytes = reply.expect("heartbeat exchange");
        nodes::heartbeat(&mut owner, Signer::from_pkcs8(&lab.key)?.public(), &bytes)
    })?;
    thread::scope(|threads| -> Result<()> {
        let (mut peer, server) = pair();
        let task = threads.spawn(|| node.serve_once(server, |_| panic!("unexpected heartbeat")));
        let reply = lab.step(&mut peer);
        drop(peer);
        task.join().unwrap().expect("activation handler");
        assert_eq!(reply, Ok(Outcome::Ready));
        Ok(())
    })?;
    lab.check(Phase::Ready, State::Succeeded, None, 1)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn recovery_scan_includes_automatic_flash_placement() -> Result<()> {
    let mut lab = Lab::new()?;
    let db = &lab.db;
    let spec = SandboxSpec::new(
        RuntimeProfile::Auto,
        "flash.v2".into(),
        Limits::new(1000, 384)?,
        vec![Capability::Script],
        Labels::new(),
    )?;
    let cursor = Some(lab.op.id);
    lab.op = db
        .pool(1)
        .transaction(db.scope, |r| r.create(&spec, [3; 32], 10))?;
    let scan = || {
        db.scheduler(1)
            .transaction(db.scope, |r| r.activations(cursor, 64))
    };
    assert_eq!(scan()?, [lab.op.id]);
    let mut peer = Partition {
        agent: lab.agent(Slot::default())?,
        after_effect: true,
        delayed: vec![],
    };
    assert_eq!(lab.step(&mut peer), Err(Code::OutcomeUnknown));
    assert_eq!(scan()?, [lab.op.id]);
    assert_eq!(lab.step(&mut Local(peer.agent))?, Outcome::Ready);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn recovery_scan_does_not_infer_runner_renewal_from_inspection() -> Result<()> {
    let lab = Lab::new()?;
    let db = &lab.db;
    let mut peer = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut peer)?, Outcome::Ready);
    lab.refresh(&mut peer.0, true)?;
    let mut lost = Partition {
        agent: peer.0,
        after_effect: false,
        delayed: vec![],
    };
    assert_eq!(lab.step(&mut lost), Err(Code::OutcomeUnknown));
    let mut restored = Local(lost.agent);
    assert_eq!(lab.step(&mut restored)?, Outcome::Ready);
    // Inspection establishes liveness, not that the runner received the extension.
    let scan = || {
        db.scheduler(1)
            .transaction(db.scope, |r| r.activations(None, 1))
    };
    assert_eq!(scan()?, [lab.op.id]);
    assert_eq!(lab.step(&mut restored)?, Outcome::Ready);
    assert!(scan()?.is_empty());
    Ok(())
}
