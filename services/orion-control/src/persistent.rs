//! One bounded blocking worker owns the synchronous PostgreSQL connection.
//! Lost connections are replaced between requests. Never retry a mutation
//! or silently switch to the in-memory authority on error.
use orion_domain::Scope;
use orion_errors::{Code, Result};
use orion_store::{Pool, Repository};
use postgres::{Config, NoTls};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::mpsc::{self, RecvTimeoutError, TrySendError},
    time::Duration,
};
use tokio::sync::oneshot;

pub fn database(env: &mut BTreeMap<String, String>) -> std::result::Result<Config, &'static str> {
    let socket = env
        .remove("ORION__CONTROL__DB_SOCKET")
        .ok_or("missing socket directory")?;
    let path = Path::new(&socket);
    let info = path
        .symlink_metadata()
        .map_err(|_| "invalid socket directory")?;
    if !path.is_absolute() || !info.is_dir() || info.permissions().mode() & 0o077 != 0 {
        return Err("private PostgreSQL socket directory required");
    }
    let mut name = |key: &str| {
        env.remove(key)
            .filter(|value| {
                (1..=63).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            .ok_or("invalid database name or role")
    };
    let mut db = Config::new();
    db.host_path(path)
        .dbname(&name("ORION__CONTROL__DB_NAME")?)
        .user(&name("ORION__CONTROL__DB_USER")?)
        .application_name("orion-control-model")
        .connect_timeout(Duration::from_secs(2));
    Ok(db)
}

type Job = Box<dyn FnOnce(Option<&Pool>) -> Result<()> + Send>;
pub struct Worker(mpsc::SyncSender<Job>);

fn connect(db: &Config, publish: bool) -> Result<Pool> {
    let clients = vec![db.connect(NoTls).map_err(|_| Code::Unavailable)?];
    if publish {
        Pool::publisher(clients)
    } else {
        Pool::new(clients)
    }
}

impl Worker {
    pub async fn open(db: Config, scope: Scope, publish: bool) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Job>(64);
        let (ready, started) = oneshot::channel();
        std::thread::Builder::new()
            .name("orion-postgres-model".into())
            .spawn(move || {
                let mut pool = connect(&db, publish).ok();
                if ready.send(pool.is_some()).is_err() || pool.is_none() {
                    return;
                }
                let mut delay = Duration::ZERO;
                loop {
                    let job = match rx.recv_timeout(delay) {
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => None,
                        Ok(job) => Some(job),
                    };
                    if pool.is_none() {
                        pool = connect(&db, publish).ok();
                    }
                    delay = Duration::from_millis(250);
                    if let Some(job) = job
                        && job(pool.as_ref()).is_err()
                    {
                        pool = None;
                        continue;
                    }
                    let Some(p) = &pool else { continue };
                    // A crash can lose a wakeup, never the committed operation.
                    // Drain one event and one phase per turn for request fairness.
                    let progress = orion_eventing::dispatch_once(&p.model_outbox(), scope)
                        .and_then(|event| {
                            p.transaction(scope, |r| r.model_step(super::bootstrap::now()))
                                .map(|changed| changed || event.is_some())
                        });
                    match progress {
                        Ok(true) => delay = Duration::ZERO,
                        Ok(false) => {}
                        Err(_) => {
                            super::bootstrap::log(
                                orion_domain::RequestId::generate(),
                                "model_recovery_failed",
                                503,
                            );
                            pool = None;
                        }
                    }
                }
            })
            .map_err(|_| Code::Unavailable)?;
        if started.await != Ok(true) {
            return Err(Code::Unavailable);
        }
        Ok(Self(tx))
    }

    pub async fn call<T: Send + 'static>(
        &self,
        scope: Scope,
        f: impl FnOnce(&mut Repository<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (send, receive) = oneshot::channel();
        self.0
            .try_send(Box::new(move |pool| {
                if send.is_closed() {
                    return Ok(());
                }
                let result = pool
                    .ok_or(Code::Unavailable)
                    .and_then(|p| p.transaction(scope, f));
                let replace = matches!(result, Err(Code::Unavailable | Code::OutcomeUnknown));
                let _ = send.send(result);
                if replace {
                    Err(Code::Unavailable)
                } else {
                    Ok(())
                }
            }))
            .map_err(|e| match e {
                TrySendError::Full(_) => Code::ResourceExhausted,
                TrySendError::Disconnected(_) => Code::Unavailable,
            })?;
        receive.await.map_err(|_| Code::OutcomeUnknown)?
    }
}

#[test]
fn private_socket_and_explicit_role_required() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let mut settings = BTreeMap::from([
        (
            "ORION__CONTROL__DB_SOCKET".into(),
            path.display().to_string(),
        ),
        ("ORION__CONTROL__DB_NAME".into(), "private".into()),
        ("ORION__CONTROL__DB_USER".into(), "reader".into()),
    ]);
    let mode =
        |bits| std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
    mode(0o755);
    assert!(database(&mut settings.clone()).is_err());
    mode(0o700);
    assert!(database(&mut settings.clone()).is_ok());
    for key in settings.keys() {
        let mut missing = settings.clone();
        missing.remove(key);
        assert!(database(&mut missing).is_err());
    }
    settings.insert(
        "ORION__CONTROL__DB_USER".into(),
        "owner host=external".into(),
    );
    assert!(database(&mut settings).is_err());
}
