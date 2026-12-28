//! Fixed destructive tests in the opt-in debug qualification build only.
//! The service manager injects the test name. No wire message selects it.
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::net::UnixStream,
    process::Command,
    thread,
    time::{Duration, Instant},
};
fn selected(test: &str) -> bool {
    std::env::var("ORION_FAULT").is_ok_and(|v| v == test)
}
fn pause(name: &str) {
    eprintln!("qualification barrier {name}");
    thread::sleep(Duration::from_secs(10));
}
pub fn before_connect() -> io::Result<()> {
    if selected("resources") {
        let mut files = Vec::new();
        for _ in 0..33 {
            match File::open("/dev/null") {
                Ok(f) => files.push(f),
                Err(e) if e.raw_os_error() == Some(24) => break,
                Err(e) => return Err(e),
            }
        }
        if files.is_empty() || files.len() >= 32 {
            return Err(io::Error::other("no descriptor cap"));
        }
        drop(files);
        let mut scratch = File::create("/tmp/fill")?;
        let err = scratch
            .write_all(&vec![1; 5 * 1024 * 1024])
            .expect_err("missing scratch quota");
        if err.raw_os_error() != Some(28) {
            return Err(err);
        }
        drop(scratch);
        fs::remove_file("/tmp/fill")?;
        let mut threads = Vec::new();
        for _ in 0..17 {
            match thread::Builder::new()
                .stack_size(128 * 1024)
                .spawn(thread::park)
            {
                Ok(t) => threads.push(t),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        if threads.is_empty() || threads.len() >= 16 {
            return Err(io::Error::other("no task cap"));
        }
        for t in threads {
            t.thread().unpark();
            t.join().map_err(|_| io::Error::other("probe thread"))?;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(650) {
            std::hint::spin_loop();
        }
        eprintln!("qualification barrier resources");
        thread::sleep(Duration::from_millis(800));
    }
    if selected("memory") {
        // Bound the probe even if the host is incorrectly provisioned.
        let mut pages = vec![0_u8; 80 * 1024 * 1024];
        for p in pages.chunks_mut(4096) {
            p[0] = 1;
        }
        std::hint::black_box(pages);
        return Err(io::Error::other("missing memory limit"));
    }
    Ok(())
}
pub fn connected(mut socket: &UnixStream) -> io::Result<()> {
    if selected("bad-reply") {
        let _: orion_protocol::Request = orion_protocol::read_frame(&mut socket)?;
        socket.write_all(&u32::MAX.to_be_bytes())?;
        return Err(io::Error::other("injected oversized reply"));
    }
    Ok(())
}
pub fn activating() {
    if selected("activation") {
        pause("activation");
    }
}
pub fn executing() -> io::Result<()> {
    if selected("exec") {
        let mut child = Command::new("/orion-runner")
            .arg("test-descendant")
            .env_clear()
            .spawn()?;
        pause("exec");
        child.wait()?;
        return Err(io::Error::other("fixture escaped test deadline"));
    }
    Ok(())
}
