use super::*;
use orion_domain::*;
use orion_protocol::Lease;
use orion_secret_broker::Provider;
use serde_json::json;

fn setup(path: &Path) -> (Issuer, Broker, Command) {
    let scope = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    let policy = json!({"version":1,"revision":1,"project":scope.project,"grants":["checkpoint","read","write"],"host":"","addresses":[],"port":443,"tool_digest":""});
    let issuer = Issuer::new(&serde_json::to_vec(&policy).unwrap(), &[11; 32]).unwrap();
    let b = Broker {
        base: path.into(),
        creation: Mutex::new(()),
        vault: Vault::new(&[12; 32]).unwrap(),
        policy: Verified::load(&issuer.bundle().unwrap(), issuer.public(), 1).unwrap(),
    };
    let now = boot_ms();
    let cmd = Command {
        assignment: None,
        lease: Lease {
            scope,
            sandbox: SandboxId::generate(),
            fence: Fence::FIRST,
            generation: Generation::FIRST,
        },
        expires: now + 10000,
        deadline: now + 2500,
        sequence: 0,
        id: RequestId::generate(),
        action: Action::Create,
        proof: None,
    };
    (issuer, b, cmd)
}
#[test]
fn enforce_taint_before_copy_even_on_reopen() {
    let d = tempfile::tempdir().unwrap();
    let (issuer, b, mut cmd) = setup(d.path());
    let s = b.open(&cmd).unwrap();
    let secret = Provider::development(b"synthetic".to_vec(), until(cmd.expires));
    secret.expose("dev/sign", &s.dir, |_| {}).unwrap();
    drop(s);
    cmd.action = Action::Resume;
    let mut s = b.open(&cmd).unwrap();
    let (socket, _peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(socket, until(cmd.deadline));
    for action in [
        Action::CheckClone,
        Action::Hibernate,
        Action::Resume,
        Action::Rewind,
    ] {
        cmd.action = action;
        issuer.bind(&mut cmd, boot_ms()).unwrap();
        assert!(matches!(
            b.handle(&mut s, &cmd, &mut channel),
            Err(Code::Forbidden)
        ));
    }
    for name in ["state", "checkpoint", "checkpoint.pending"] {
        assert!(!s.dir.join(name).exists());
    }
}
#[test]
fn verify_every_frame_and_retire_replayed_session() {
    let d = tempfile::tempdir().unwrap();
    let (issuer, b, mut cmd) = setup(d.path());
    let (socket, peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(peer, until(cmd.deadline));
    let task = std::thread::spawn(move || b.serve(socket));
    for (i, action) in [
        Action::Create,
        Action::Capability {
            grant: Grant::Write,
            input: r#"{"path":"note","data":"ok"}"#.into(),
            limit: 8,
        },
        Action::Capability {
            grant: Grant::Read,
            input: "note".into(),
            limit: 8,
        },
    ]
    .into_iter()
    .enumerate()
    {
        cmd.sequence = i as u64;
        cmd.action = action;
        cmd.id = RequestId::generate();
        issuer.bind(&mut cmd, boot_ms()).unwrap();
        write_frame(&mut channel, &cmd).unwrap();
        let response = read_frame::<Reply>(&mut channel)
            .unwrap()
            .verify(&cmd)
            .unwrap();
        if i == 2 {
            assert_eq!(response.stdout, "ok")
        }
    }
    write_frame(&mut channel, &cmd).unwrap();
    assert!(read_frame::<Reply>(&mut channel).is_err());
    assert!(task.join().unwrap().is_err());
}

#[test]
fn exposure_after_initial_barrier_prevents_publication() {
    let root = tempfile::tempdir().unwrap();
    let (issuer, broker, mut cmd) = setup(root.path());
    let mut session = broker.open(&cmd).unwrap();
    let path = session.dir.clone();
    cmd.action = Action::Hibernate;
    issuer.bind(&mut cmd, boot_ms()).unwrap();
    let (server, client) = UnixStream::pair().unwrap();
    let end = until(cmd.deadline);
    let mut receiver = Channel::new(server, end);
    let mut sender = Channel::new(client, end);
    std::thread::scope(|threads| {
        let request = threads.spawn(|| broker.handle(&mut session, &cmd, &mut receiver));
        read_frame::<Reply>(&mut sender)
            .unwrap()
            .verify(&cmd)
            .unwrap();
        // Simulate a new fail-closed exposure marker while the VM is frozen.
        fs::write(path.join("taint"), "SnapshotBlocked").unwrap();
        write_image(&mut sender, b"synthetic checkpoint").unwrap();
        assert!(matches!(request.join().unwrap(), Err(Code::Forbidden)));
    });
    assert!(path.join("taint").exists());
    for name in ["state", "checkpoint", "checkpoint.pending"] {
        assert!(!path.join(name).exists());
    }
}

#[test]
fn managed_stream_authenticates_each_extension_and_rejects_owner_changes() {
    for tamper in ["proof", "grant", "old", "new", "storage", "replay", "stop"] {
        let d = tempfile::tempdir().unwrap();
        let (issuer, b, mut cmd) = setup(d.path());
        cmd.assignment = Some([7; 32]);
        let (socket, peer) = UnixStream::pair().unwrap();
        let mut channel = Channel::new(peer, until(cmd.deadline));
        let task = std::thread::spawn(move || b.serve(socket));
        let expiry = cmd.expires + 2000;
        for action in [
            Action::Create,
            Action::Renew { until: expiry },
            Action::Inspect,
        ] {
            cmd.id = RequestId::generate();
            cmd.action = action;
            issuer.bind(&mut cmd, boot_ms()).unwrap();
            write_frame(&mut channel, &cmd).unwrap();
            read_frame::<Reply>(&mut channel)
                .unwrap()
                .verify(&cmd)
                .unwrap();
            cmd.sequence += 1;
            cmd.expires = cmd.accepted_expiry();
        }
        cmd.id = RequestId::generate();
        cmd.action = Action::Renew {
            until: expiry + 1000,
        };
        issuer.bind(&mut cmd, boot_ms()).unwrap();
        match tamper {
            "proof" => cmd.proof = None,
            "grant" => {
                cmd.assignment = Some([8; 32]);
                issuer.bind(&mut cmd, boot_ms()).unwrap();
            }
            "old" => {
                cmd.expires -= 1;
                issuer.bind(&mut cmd, boot_ms()).unwrap();
            }
            "new" => {
                cmd.action = Action::Renew {
                    until: expiry + 1001,
                }
            }
            "storage" => {
                cmd.action = Action::Hibernate;
                assert_eq!(issuer.bind(&mut cmd, boot_ms()), Err(Code::Forbidden));
            }
            "replay" => {
                cmd.sequence -= 1;
                issuer.bind(&mut cmd, boot_ms()).unwrap();
            }
            "stop" => cmd.action = Action::Terminate,
            _ => unreachable!(),
        }
        write_frame(&mut channel, &cmd).unwrap();
        assert!(read_frame::<Reply>(&mut channel).is_err(), "{tamper}");
        assert!(task.join().unwrap().is_err(), "{tamper}");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
    }
}

fn request(
    issuer: &Issuer,
    channel: &mut Channel,
    cmd: &mut Command,
    action: Action,
) -> Result<Streams> {
    cmd.action = action;
    cmd.id = RequestId::generate();
    issuer.bind(cmd, boot_ms()).unwrap();
    write_frame(&mut *channel, cmd).unwrap();
    read_frame::<Reply>(channel).unwrap().verify(cmd)
}

#[test]
fn managed_handoff_binds_signed_receipt_and_consumes_before_reply() {
    const MEMORY: &[u8] = b"synthetic managed VM state";
    let d = tempfile::tempdir().unwrap();
    let (issuer, broker, mut cmd) = setup(d.path());
    cmd.assignment = Some([11; 32]);
    cmd.lease.fence = Fence::FIRST.next().unwrap();
    let source = cmd.lease;
    let name = writer(&cmd).unwrap().name();
    let dir = d.path().join(format!("managed-{name}"));
    let record = d.path().join(REGISTRY).join(name).join("authority");
    let ready = dir.join("checkpoint/ready");
    let (socket, peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(peer, until(cmd.deadline));
    let task = std::thread::spawn(move || broker.serve(socket));
    request(&issuer, &mut channel, &mut cmd, Action::CreateStored).unwrap();
    assert!(record.is_file());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    let expiry = cmd.expires + 1000;
    cmd.sequence += 1;
    request(
        &issuer,
        &mut channel,
        &mut cmd,
        Action::Renew { until: expiry },
    )
    .unwrap();
    cmd.expires = expiry;
    cmd.sequence += 1;
    let barrier = request(&issuer, &mut channel, &mut cmd, Action::HibernateStored).unwrap();
    assert!(barrier.stdout.is_empty());
    write_image(&mut channel, MEMORY).unwrap();
    let checkpoint = read_frame::<Reply>(&mut channel)
        .unwrap()
        .verify(&cmd)
        .unwrap()
        .checkpoint()
        .unwrap();
    task.join().unwrap().unwrap();
    assert_eq!(
        &checkpoint,
        orion_artifacts::Digest::of(&fs::read(&ready).unwrap()).as_bytes()
    );
    assert!(!dir.join("files").exists());

    // Restart with only the original policy, vault root and persistent storage.
    let broker = Broker {
        base: d.path().into(),
        creation: Mutex::new(()),
        vault: Vault::new(&[12; 32]).unwrap(),
        policy: Verified::load(&issuer.bundle().unwrap(), issuer.public(), 1).unwrap(),
    };
    cmd.sequence = 0;
    cmd.assignment = None;
    cmd.action = Action::Discard;
    issuer.bind(&mut cmd, boot_ms()).unwrap();
    assert!(broker.open(&cmd).is_err());
    cmd.assignment = Some([12; 32]);
    cmd.lease.generation = source.generation.next().unwrap().next().unwrap();
    cmd.lease.fence = source.fence.next().unwrap();
    cmd.action = Action::ResumeStored {
        checkpoint: [13; 32],
    };
    issuer.bind(&mut cmd, boot_ms()).unwrap();
    assert!(broker.open(&cmd).is_err());
    assert!(ready.is_file());

    let (socket, peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(peer, until(cmd.deadline));
    std::thread::scope(|scope| {
        let task = scope.spawn(|| broker.serve(socket));
        request(
            &issuer,
            &mut channel,
            &mut cmd,
            Action::ResumeStored { checkpoint },
        )
        .unwrap();
        assert!(!ready.exists());
        assert_eq!(read_image(&mut channel).unwrap().as_slice(), MEMORY);
        read_frame::<Reply>(&mut channel)
            .unwrap()
            .verify(&cmd)
            .unwrap();
        assert!(broker.open(&cmd).is_err());
        cmd.sequence += 1;
        request(&issuer, &mut channel, &mut cmd, Action::Terminate).unwrap();
        assert!(!dir.exists());
        assert!(record.is_file());
        task.join().unwrap().unwrap();
    });
    cmd.sequence = 0;
    cmd.action = Action::ResumeStored { checkpoint };
    issuer.bind(&mut cmd, boot_ms()).unwrap();
    assert!(broker.open(&cmd).is_err());
    cmd.lease = source;
    cmd.assignment = Some([11; 32]);
    cmd.action = Action::CreateStored;
    issuer.bind(&mut cmd, boot_ms()).unwrap();
    assert!(broker.open(&cmd).is_err());
    assert!(!dir.exists());
}

#[test]
fn managed_stop_never_acknowledges_or_erases_unexpected_data() {
    let d = tempfile::tempdir().unwrap();
    let (issuer, broker, mut cmd) = setup(d.path());
    cmd.assignment = Some([21; 32]);
    cmd.lease.fence = Fence::FIRST.next().unwrap();
    let dir = d
        .path()
        .join(format!("managed-{}", writer(&cmd).unwrap().name()));
    let (socket, peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(peer, until(cmd.deadline));
    let task = std::thread::spawn(move || broker.serve(socket));
    request(&issuer, &mut channel, &mut cmd, Action::CreateStored).unwrap();
    let unexpected = dir.join("foreign");
    fs::write(&unexpected, []).unwrap();
    cmd.sequence += 1;
    assert!(request(&issuer, &mut channel, &mut cmd, Action::Terminate).is_err());
    task.join().unwrap().unwrap();
    assert!(unexpected.exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}
