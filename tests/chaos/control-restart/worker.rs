//! Single-use process fixture. It owns a lock until a fixed local deadline.
//! No guest, runner authority, database credentials or signal by saved PID.
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_node::activation::{Deadline, Runner, Status};
use orion_placement::{Lease, Resources};
use orion_protocol::activation::{Action, Command};
use std::{
    env,
    fs::{File, TryLockError},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{self, Stdio},
    thread,
    time::{Duration, Instant},
};

const CHILD: &str = "ORION_TEST_ACTIVATION_SLOT";
const OWNER: &str = "ORION_TEST_ACTIVATION_OWNER";

pub(super) struct Worker {
    claim: PathBuf,
    running: PathBuf,
}

pub(super) fn new(root: &Path) -> Worker {
    Worker {
        claim: root.join("slot-claim"),
        running: root.join("slot-running"),
    }
}

fn subprocess() -> process::Command {
    let mut cmd = process::Command::new(env::current_exe().unwrap());
    cmd.env_clear()
        .args(["--ignored", "--exact", "worker::independent_expiry"]);
    cmd
}

fn poll(until: Instant, done: impl Fn() -> Result<bool>) -> Result<()> {
    while !done()? {
        if Instant::now() >= until {
            return Err(Code::DeadlineExceeded);
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

impl Worker {
    fn record(&self) -> Result<(File, Command, u64)> {
        let file = File::open(&self.claim).map_err(|_| Code::Unavailable)?;
        let (cmd, ms) = serde_json::from_reader((&file).take(8192)).map_err(|_| Code::Internal)?;
        Ok((file, cmd, ms))
    }

    fn run(&self) -> Result<()> {
        let (file, _, ms) = self.record()?;
        file.try_lock().map_err(|_| Code::Conflict)?;
        let stop = Deadline::from_local_millis(ms)?;
        File::create_new(&self.running).map_err(|_| Code::Conflict)?;
        while !stop.expired() {
            thread::sleep(stop.remaining().min(Duration::from_millis(20)));
        }
        // Kernel releases the lock even on abrupt exit.
        process::exit(0)
    }

    fn stopped(file: &File) -> Result<bool> {
        // Only the slot owns an exclusive lock. Concurrent observers take
        // shared locks, so they cannot mistake each other for a live slot.
        match file.try_lock_shared() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(_) => Err(Code::Unavailable),
        }
    }

    pub(super) fn wait_for_exit(&self) -> Result<()> {
        poll(Instant::now() + Duration::from_secs(15), || {
            Ok(self.running.exists() && Self::stopped(&self.record()?.0)?)
        })
    }
}

impl Runner for Worker {
    fn start(&mut self, cmd: &Command, deadline: Deadline) -> Result<Status> {
        if deadline.expired() {
            return Err(Code::DeadlineExceeded);
        }
        let claim = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&self.claim)
            .map_err(|_| Code::Conflict)?;
        serde_json::to_writer(&claim, &(cmd, deadline.as_millis())).map_err(|_| Code::Internal)?;
        claim.sync_all().map_err(|_| Code::Unavailable)?;
        let mut child = subprocess()
            .env(CHILD, self.claim.parent().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Code::Unavailable)?;
        thread::spawn(move || child.wait());
        poll(Instant::now() + Duration::from_secs(2), || {
            Ok(self.running.exists())
        })?;
        self.inspect(cmd)
    }

    fn inspect(&mut self, cmd: &Command) -> Result<Status> {
        if !self.claim.try_exists().map_err(|_| Code::Unavailable)? {
            return Ok(Status::Stopped);
        }
        let (file, owner, ms) = self.record()?;
        if (owner.scope, owner.lease, owner.digest) != (cmd.scope, cmd.lease, cmd.digest) {
            return Err(Code::StaleFence);
        }
        if !self.running.exists() {
            // A launch may be in flight. Never report it as stopped.
            return Ok(Status::Unknown);
        }
        if Self::stopped(&file)? {
            return Ok(Status::Stopped);
        }
        Ok(Deadline::from_local_millis(ms).map_or(Status::Unknown, Status::Ready))
    }

    fn renew(&mut self, _: &Command, _: Deadline) -> Result<Status> {
        Err(Code::UnsupportedCapability)
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn independent_expiry() -> Result<()> {
    if let Some(root) = env::var_os(CHILD) {
        return new(Path::new(&root)).run();
    }
    if let Some(root) = env::var_os(OWNER) {
        let mut worker = new(Path::new(&root));
        let cmd = serde_json::from_str(&env::var("ORION_TEST_GRANT").unwrap()).unwrap();
        let stop = Deadline::from_local_millis(Deadline::local_millis() + 1500)?;
        assert!(matches!(worker.start(&cmd, stop)?, Status::Ready(_)));
        process::exit(87);
    }
    let root = tempfile::tempdir().unwrap();
    let mut cmd = Command {
        scope: Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        },
        lease: Lease {
            id: uuid::Uuid::new_v4(),
            operation: OperationId::generate(),
            sandbox: SandboxId::generate(),
            node: NodeId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
            resources: Resources {
                cpu_millis: 1000,
                memory_mib: 384,
                disk_mib: 5,
                slots: 1,
            },
        },
        digest: [3; 32],
        challenge: RequestId::generate(),
        ticket: RequestId::generate(),
        action: Action::Start,
        budget_ms: 2500,
    };
    let output = subprocess()
        .env(OWNER, root.path())
        .env("ORION_TEST_GRANT", serde_json::to_string(&cmd).unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(87), "{output:?}");
    let mut worker = new(root.path());
    cmd.action = Action::Inspect;
    let Status::Ready(stop) = worker.inspect(&cmd)? else {
        panic!("worker lost with its parent")
    };
    let mut stale = cmd;
    stale.lease.fence = stale.lease.fence.next()?;
    assert!(matches!(worker.inspect(&stale), Err(Code::StaleFence)));
    let mut duplicate = cmd;
    duplicate.action = Action::Start;
    assert_eq!(worker.start(&duplicate, stop), Err(Code::Conflict));
    worker.wait_for_exit()?;
    assert!(stop.expired());
    assert!(matches!(worker.inspect(&cmd)?, Status::Stopped));
    Ok(())
}
