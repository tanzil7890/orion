//! Bound the process even when the fixture's main thread stops making progress.
use std::{
    io,
    sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    thread,
    time::Instant,
};
pub fn start(startup: Instant) -> io::Result<SyncSender<Instant>> {
    let (send, recv) = sync_channel::<Instant>(1);
    thread::Builder::new()
        .name("orion-watchdog".into())
        .spawn(move || {
            match recv.recv_timeout(startup.saturating_duration_since(Instant::now())) {
                Ok(deadline) => {
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    std::process::exit(124);
                }
                Err(RecvTimeoutError::Timeout) => std::process::exit(124),
                Err(RecvTimeoutError::Disconnected) => {}
            }
        })?;
    Ok(send)
}
