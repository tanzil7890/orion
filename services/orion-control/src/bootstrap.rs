use crate::{config::Config, transport};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use orion_application::Control;
use orion_domain::RequestId;
use orion_runtime_api::Backend;
use orion_runtime_fake::Fake;
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::Notify, task::JoinSet};

pub struct App<B> {
    #[cfg(feature = "dev-postgres")]
    pub database: Option<crate::persistent::Worker>,
    #[cfg(all(target_os = "linux", feature = "dev-flash"))]
    pub flash: Option<orion_node::flash::Pool>,
    pub config: Config,
    pub store: Mutex<Control<B>>,
    pub work: Notify,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn log(id: RequestId, event: &str, status: u16) {
    eprintln!(
        "{}",
        json!({"service":"orion-control","version":env!("CARGO_PKG_VERSION"),"trace_id":id,"event":event,"status":status})
    );
}
#[tokio::main(worker_threads = 2)]
pub async fn serve(config: Config) -> Result<(), &'static str> {
    #[cfg(all(target_os = "linux", feature = "dev-flash"))]
    if let Some(brokered) = config.flash {
        let pool = orion_node::flash::Pool::bind(brokered, config.principal.scope.project)
            .map_err(|_| "Flash supervisor unavailable")?;
        return serve_with(config, pool.clone(), Some(pool)).await;
    }
    serve_with(
        config,
        Fake::default(),
        #[cfg(all(target_os = "linux", feature = "dev-flash"))]
        None,
    )
    .await
}
async fn serve_with<B: Backend + 'static>(
    config: Config,
    backend: B,
    #[cfg(all(target_os = "linux", feature = "dev-flash"))] flash: Option<orion_node::flash::Pool>,
) -> Result<(), &'static str> {
    #[cfg(feature = "dev-postgres")]
    let database = match &config.database {
        Some(db) => Some(
            crate::persistent::Worker::open(
                db.clone(),
                config.principal.scope,
                config.catalog.is_some(),
            )
            .await
            .map_err(|_| "PostgreSQL model unavailable")?,
        ),
        None => None,
    };
    #[cfg(feature = "dev-postgres")]
    let mode = if database.is_some() {
        "postgres-model"
    } else {
        "development"
    };
    #[cfg(not(feature = "dev-postgres"))]
    let mode = "development";
    let listener = TcpListener::bind(config.address)
        .await
        .map_err(|_| "cannot bind development address")?;
    let addr = listener
        .local_addr()
        .map_err(|_| "cannot read listener address")?;
    let app = Arc::new(App {
        #[cfg(feature = "dev-postgres")]
        database,
        config,
        store: Mutex::new(Control::new(backend)),
        #[cfg(all(target_os = "linux", feature = "dev-flash"))]
        flash,
        work: Notify::new(),
    });
    let mut clients = JoinSet::new();
    let start = Instant::now();
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "cannot observe termination")?;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    println!(
        "{}",
        json!({"service":"orion-control","version":env!("CARGO_PKG_VERSION"),"trace_id":RequestId::generate(),"event":"listening","address":addr,"mode":mode})
    );
    loop {
        tokio::select! {
            _=&mut interrupt=>break,
            _=terminate.recv()=>break,
            _=app.work.notified()=>{
                drain(app.clone(),start).await?;
            }
            Some(res)=clients.join_next(), if !clients.is_empty()=>{
                if res.is_err(){return Err("client task failed")}
            }
            result=listener.accept(), if clients.len()<64=>{
                let (stream,_)=result.map_err(|_|"listener failed")?;
                let shared=app.clone();
                clients.spawn(async move {
                    let handler=service_fn(move |req|transport::handle(shared.clone(),req));
                    let mut http=http1::Builder::new();
                    http.keep_alive(false).max_buf_size(32768).max_headers(48);
                    let conn=http.serve_connection(TokioIo::new(stream),handler);
                    let _=tokio::time::timeout(Duration::from_secs(5),conn).await;
                });
            }
        }
    }
    drop(listener);
    while let Some(outcome) = clients.join_next().await {
        outcome.map_err(|_| "client task failed")?;
    }
    drain(app.clone(), start).await?;
    log(RequestId::generate(), "stopped", 0);
    Ok(())
}
async fn drain<B: Backend + 'static>(app: Arc<App<B>>, start: Instant) -> Result<(), &'static str> {
    tokio::task::spawn_blocking(move || {
        let mut store = app.store.lock().map_err(|_| "store unavailable")?;
        while store
            .reconcile(now(), start.elapsed().as_millis() as u64)
            .map_err(|_| "reconciliation failed")?
        {}
        Ok(())
    })
    .await
    .map_err(|_| "worker failed")?
}
