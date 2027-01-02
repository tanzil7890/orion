//! One controller process per recovery cut. Only the provisioning subcommand
//! uses the private cluster owner. No controller state is needed for discovery.
#[cfg(unix)]
#[path = "../../../integration/postgres/fixture.rs"]
#[allow(dead_code)] // Only the migration and provisioning helpers are shared.
mod fixture;
#[cfg(unix)]
#[path = "../../../integration/postgres/profile.rs"]
#[allow(dead_code)] // No script-only profile in this suite.
mod profile;

#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("Linux peer credentials and KVM required");
}

#[cfg(target_os = "linux")]
fn main() {
    let policy =
        orion_policy::Policy::compile(&std::fs::read("/run/orion-flash-config/policy").unwrap())
            .unwrap();
    let digest = hex::decode(policy.digest().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    controller::run(
        orion_protocol::flash::Hello::current().template_digest(),
        digest,
    )
    .expect("database-controlled KVM qualification");
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod controller {
    use super::{fixture::Fixture, profile};
    use orion_control::wiring::reconcile::{Endpoint, Peer, Reconciler};
    use orion_control::wiring::route::Authority;
    use orion_crypto::route_token::Signer as RouteSigner;
    use orion_domain::*;
    use orion_errors::{Code, Result};
    use orion_placement::{Lease, Resources};
    use orion_protocol::{Channel, activation::*, read_frame, write_frame};
    use orion_store::{Pool, nodes};
    use postgres::{Client, Config, NoTls};
    use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
    use std::{
        env, fs,
        os::unix::net::UnixStream,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn key() -> Vec<u8> {
        Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .unwrap()
            .as_ref()
            .to_vec()
    }

    fn provision(project: ProjectId, digest: [u8; 32]) -> Result<()> {
        let db = Fixture::new();
        let scope = Scope {
            project,
            ..db.scope
        };
        db.provision(scope);
        let mut node = profile::node(Resources {
            cpu_millis: 1000,
            memory_mib: 384,
            disk_mib: STORED_DISK_MIB,
            slots: 1,
        });
        node.template_digest = digest;
        node.region = "local".into();
        node.failure_domain = "local-a".into();
        node.cpu_domain = "local".into();
        node.security_baseline = "apparmor".into();
        let (agent, control, routing) = (key(), key(), key());
        let route_public = RouteSigner::from_pkcs8(1, &routing)?.public();
        let public = Signer::from_pkcs8(&agent)?.public();
        let mut owner = db.owner();
        nodes::enroll(&mut owner, &node, public)?;
        owner.batch_execute(&format!("
            CREATE ROLE orion_report NOLOGIN;
            GRANT USAGE ON SCHEMA orion TO orion_report;
            GRANT SELECT, UPDATE (heartbeat_challenge,heartbeat_until,descriptor,last_heartbeat,valid_until)
                ON orion.placement_nodes TO orion_report;
            CREATE ROLE orion_qualify LOGIN NOINHERIT;
            GRANT orion_report, {0}_scheduler, {0} TO orion_qualify;", db.name)).unwrap();
        // This stdout is a private pipe to the supervisor. Never log the material.
        serde_json::to_writer(
            std::io::stdout(),
            &(
                (scope, &node, Signer::from_pkcs8(&control)?.public(), agent),
                (scope, node.id, public, control, db.name, routing),
                (node.id, route_public),
            ),
        )
        .unwrap();
        Ok(())
    }

    fn connect(db: &str, role: &str) -> Client {
        let mut client = Config::new()
            .host_path(env::var("ORION_TEST_PG_SOCKET").unwrap())
            .user("orion_qualify")
            .dbname(db)
            .connect(NoTls)
            .unwrap();
        client.batch_execute(&format!("SET ROLE {role}")).unwrap();
        client
    }

    fn channel(kind: &str) -> Result<Channel> {
        let stream =
            UnixStream::connect("/run/orion-managed/node.sock").map_err(|_| Code::Unavailable)?;
        #[cfg(target_os = "linux")]
        if rustix::net::sockopt::socket_peercred(&stream)
            .map_err(|_| Code::Unauthenticated)?
            .uid
            .as_raw()
            != orion_protocol::flash::NODE_UID
        {
            return Err(Code::Forbidden);
        }
        let mut channel = Channel::new(stream, Instant::now() + Duration::from_secs(5));
        write_frame(&mut channel, &kind).map_err(|_| Code::Unavailable)?;
        Ok(channel)
    }

    fn admin(message: serde_json::Value) -> Result<serde_json::Value> {
        let stream = UnixStream::connect("/run/orion-edge-admin/control.sock")
            .map_err(|_| Code::Unavailable)?;
        #[cfg(target_os = "linux")]
        if rustix::net::sockopt::socket_peercred(&stream)
            .map_err(|_| Code::Unauthenticated)?
            .uid
            .as_raw()
            != 60976
        {
            return Err(Code::Forbidden);
        }
        let mut ch = Channel::new(stream, Instant::now() + Duration::from_secs(2));
        write_frame(&mut ch, &message).map_err(|_| Code::Unavailable)?;
        read_frame(ch).map_err(|_| Code::Unavailable)?
    }

    fn replicate(update: String) -> Result<()> {
        // Apply revocations at the final enforcement point before the edge.
        let mut ch = channel("directory")?;
        write_frame(&mut ch, &update).map_err(|_| Code::Unavailable)?;
        read_frame::<Result<()>>(ch).map_err(|_| Code::Unavailable)??;
        admin(serde_json::json!({"type":"push","update":update}))?;
        Ok(())
    }

    fn probe(lease: Lease, name: &str) -> Result<String> {
        let mut stream = channel("probe")?;
        write_frame(&mut stream, &(lease, name)).map_err(|_| Code::Unavailable)?;
        read_frame(stream).map_err(|_| Code::Unavailable)?
    }

    struct Cut<'a> {
        peer: Peer<'a>,
        public: [u8; 32],
        expected: Action,
    }
    impl Endpoint for Cut<'_> {
        fn offer(&mut self, scope: Scope, lease: Lease, request: RequestId) -> Result<Vec<u8>> {
            self.peer.offer(scope, lease, request)
        }
        fn deliver(&mut self, signed: &[u8]) -> Result<Vec<u8>> {
            let command = verify::<Command>(self.peer.control.public(), signed)?;
            assert_eq!(command.action, self.expected);
            let bytes = self.peer.deliver(signed)?;
            let receipt = verify::<Receipt>(self.public, &bytes)?;
            assert_eq!(receipt.command, command);
            let lease = command.lease;
            match (command.action, receipt.outcome) {
                (Action::StartStored, Outcome::Ready) => {
                    assert_eq!(probe(lease, "increment")?, "1");
                    println!(
                        "{}",
                        serde_json::to_string(&(lease, probe(lease, "identity")?)).unwrap()
                    );
                }
                (Action::Hibernate, Outcome::Hibernated { checkpoint }) => {
                    println!("{}", serde_json::to_string(&checkpoint).unwrap());
                }
                (Action::Resume { .. }, Outcome::Ready) => {
                    assert_eq!(probe(lease, "read")?, "1");
                    println!(
                        "{}",
                        serde_json::to_string(&(lease, probe(lease, "identity")?)).unwrap()
                    );
                }
                (Action::Stop, Outcome::Stopped) => (),
                (Action::Inspect | Action::Renew | Action::Start, _) => return Ok(bytes),
                pair => panic!("unexpected live result {pair:?}"),
            }
            // Simulate process death exactly after the effect. Neither acceptance
            // nor uncertain_activation can run. The next process must Inspect.
            std::process::exit(42)
        }
    }

    fn charges(report: &mut Client, active: i64, disk: i64) {
        let row = report
            .query_one(
                "SELECT used_cpu,used_memory,used_slots,used_disk FROM orion.placement_nodes",
                &[],
            )
            .unwrap();
        let usage = [0, 1, 2, 3].map(|i: usize| row.get::<_, i64>(i));
        assert_eq!(usage, [1000 * active, 384 * active, active, disk]);
    }

    pub fn run(digest: [u8; 32], policy: [u8; 32]) -> Result<()> {
        let stage = env::args().nth(1).unwrap();
        if stage == "reload" {
            return read_frame::<Result<()>>(channel("reload")?).map_err(|_| Code::Unavailable)?;
        }
        if stage == "drain" || stage == "stats" {
            let command = if stage == "drain" {
                serde_json::json!({"type":"drain","grace_ms":3000})
            } else {
                serde_json::json!({"type":"stats"})
            };
            let stats = admin(command)?;
            let node: serde_json::Value =
                read_frame(channel("stats")?).map_err(|_| Code::Unavailable)?;
            println!("{}", serde_json::json!({"edge":stats,"node":node}));
            return Ok(());
        }
        if stage == "offline" {
            let (lease, identity): (Lease, String) =
                serde_json::from_reader(std::io::stdin()).unwrap();
            assert_eq!(probe(lease, "identity")?, identity);
            assert_eq!(probe(lease, "read")?, "1");
            return Ok(());
        }
        if stage == "provision" {
            use std::io::IsTerminal;
            assert!(
                !std::io::stdout().is_terminal(),
                "private provisioning pipe required"
            );
            return provision(env::args().nth(2).unwrap().parse()?, digest);
        }
        type ConfigData = (Scope, NodeId, [u8; 32], Vec<u8>, String, Vec<u8>);
        let (scope, node, public, key, db, routing): ConfigData =
            serde_json::from_slice(&fs::read("/run/orion-flash-config/controller.json").unwrap())
                .unwrap();
        let control = &Signer::from_pkcs8(&key)?;
        let peer = || {
            Ok(Peer {
                channel: channel("control")?,
                control,
            })
        };
        let mut report = connect(&db, "orion_report");
        let nonce = nodes::challenge(&mut report, node)?;
        nodes::heartbeat(&mut report, public, &peer()?.report(node, nonce)?)?;
        let scheduler = &Pool::scheduler(vec![connect(&db, &format!("{db}_scheduler"))])?;
        let api = Pool::new(vec![connect(&db, &db)])?;
        let reconcile = Reconciler { scheduler, control };
        let mut needs = profile::needs();
        needs.region = "local".into();
        needs.cpu_domain = "local".into();
        needs.security_baseline = "apparmor".into();
        needs.storage_mib = STORED_DISK_MIB - needs.artifact_mib;
        let turn = |id, expected| {
            reconcile.step(
                scope,
                id,
                &needs,
                &mut Cut {
                    peer: peer()?,
                    public,
                    expected,
                },
            )
        };
        let disk = i64::from(STORED_DISK_MIB);
        if stage == "start" {
            charges(&mut report, 0, 0);
            let op = api.transaction(scope, |r| r.create(&profile::spec(), digest, now()))?;
            turn(op.id, Action::StartStored)?;
            panic!("missed crash after launch");
        }
        if stage == "reap" {
            let id = scheduler
                .transaction(scope, |r| r.reap_one())?
                .expect("expired grant");
            let phase = api.transaction(scope, |r| {
                let op = r.operation(id)?;
                Ok(r.get(op.resource_id)?.lifecycle.status.phase)
            })?;
            assert_eq!(phase, Phase::Failed);
            charges(&mut report, 0, disk);
            return Ok(());
        }
        let routes = Authority {
            scheduler,
            signer: &RouteSigner::from_pkcs8(1, &routing)?,
        };
        if stage == "hibernate" || stage == "stop" {
            let ((prior, old_identity), (current, identity)): ((Lease, String), (Lease, String)) =
                serde_json::from_reader(std::io::stdin()).unwrap();
            let id = current.operation;
            let lease = scheduler.transaction(scope, |r| r.assignment(id))?;
            let sandbox = lease.sandbox;
            assert_eq!(lease, current);
            assert_eq!(probe(lease, "identity")?, identity);
            assert_eq!(probe(lease, "read")?, "1");
            let version = api.transaction(scope, |r| {
                Ok(r.get(sandbox)?.lifecycle.metadata.resource_version)
            })?;
            let grant = routes.issue(scope, lease, "uid-60977", policy)?;
            let intent = if stage == "hibernate" {
                reconcile.request_hibernate(scope, lease, version)?;
                Action::Hibernate
            } else {
                assert_eq!(prior.sandbox, sandbox);
                assert_eq!(prior.node, lease.node);
                assert_eq!(prior.fence.next()?, lease.fence);
                assert_eq!(prior.generation.next()?.next()?, lease.generation);
                assert_ne!(prior.id, lease.id);
                assert_eq!((old_identity.len(), identity.len()), (32, 32));
                assert_ne!(&old_identity[..16], &identity[..16]);
                assert_ne!(&old_identity[16..], &identity[16..]);
                assert_eq!(probe(prior, "increment"), Err(Code::StaleFence));
                assert_eq!(probe(lease, "read")?, "1");
                reconcile.request_stop(scope, lease, version)?;
                Action::Stop
            };
            assert!(routes.issue(scope, lease, "uid-60977", policy).is_err());
            replicate(routes.revoke(&grant.binding)?)?;
            assert_eq!(
                scheduler.transaction(scope, |r| r.activations(None, 8))?,
                [id]
            );
            turn(id, intent)?;
            panic!("missed withdrawal cut")
        }
        // Discover solely from PostgreSQL after controller loss.
        let pending = scheduler.transaction(scope, |r| r.activations(None, 8))?;
        assert_eq!(pending.len(), 1, "expected exactly one recoverable intent");
        let id = pending[0];
        let lease = scheduler.transaction(scope, |r| r.assignment(id))?;
        let sandbox = lease.sandbox;
        let version = || {
            api.transaction(scope, |r| {
                Ok(r.get(sandbox)?.lifecycle.metadata.resource_version)
            })
        };
        charges(&mut report, 1, disk);
        if stage == "unknown" {
            assert_eq!(turn(id, Action::Inspect)?, Outcome::Unknown);
            assert!(routes.issue(scope, lease, "uid-60977", policy).is_err());
            assert!(probe(lease, "read").is_err());
            assert_eq!(scheduler.transaction(scope, |r| r.reap_one())?, None);
            charges(&mut report, 1, disk);
            return Ok(());
        }
        let observed = turn(id, Action::Inspect)?;
        match stage.as_str() {
            "grant" => {
                assert_eq!(observed, Outcome::Ready);
                // Only after rediscovery, compare the pre-crash assignment
                // and guest state against the supervisor's independent record.
                let (expected, identity): (Lease, String) =
                    serde_json::from_reader(std::io::stdin()).unwrap();
                assert_eq!(lease, expected);
                assert_eq!(probe(lease, "identity")?, identity);
                assert_eq!(probe(lease, "read")?, "1");
                assert_eq!(turn(id, Action::Renew)?, Outcome::Ready);
                let grant = routes.issue(scope, lease, "uid-60977", policy)?;
                replicate(grant.update)?;
                // Private supervisor pipe only. Never log route credentials.
                use std::io::IsTerminal;
                assert!(!std::io::stdout().is_terminal());
                serde_json::to_writer(std::io::stdout(), &grant.token).unwrap();
                return Ok(());
            }
            "resume" => {
                let Outcome::Hibernated { checkpoint } = observed else {
                    panic!("missing durable checkpoint proof {observed:?}");
                };
                let expected: [u8; 32] = serde_json::from_reader(std::io::stdin()).unwrap();
                assert_eq!(checkpoint, expected);
                charges(&mut report, 0, disk);
                let op = reconcile.request_resume(scope, sandbox, version()?)?;
                turn(op.id, Action::Resume { checkpoint })?;
            }
            "delete" => {
                assert_eq!(observed, Outcome::Stopped);
                charges(&mut report, 0, 0);
                let expected = version()?;
                let op =
                    api.transaction(scope, |r| r.request(sandbox, Kind::Delete, expected, now()))?;
                assert_eq!(
                    scheduler.transaction(scope, |r| r.delete_one_stopped())?,
                    Some(op.id)
                );
                assert_eq!(
                    api.transaction(scope, |r| Ok(r.operation(op.id)?.state))?,
                    State::Succeeded
                );
                return Ok(());
            }
            _ => panic!("unexpected recovery stage"),
        }
        panic!("missed crash after {stage}")
    }
}
