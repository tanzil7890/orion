use orion_domain::*;
use orion_errors::Code;
use orion_protocol::*;
use std::io::{self, Read};

fn hello() -> Request {
    Request {
        version: VERSION,
        id: RequestId::generate(),
        sequence: 0,
        deadline_ms: 200,
        command: Command::Hello { min: 1, max: 1 },
    }
}
struct Fragmented<'a>(&'a [u8]);
impl Read for Fragmented<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(&mut buf[..1])
    }
}
#[test]
fn fragmented_and_truncated() {
    let m = hello();
    let mut raw = vec![];
    write_frame(&mut raw, &m).unwrap();
    assert_eq!(read_frame::<Request>(Fragmented(&raw)).unwrap(), m);
    for i in 0..raw.len() {
        assert!(read_frame::<Request>(&raw[..i]).is_err())
    }
    assert!(write_frame(vec![], &"x".repeat(MAX_FRAME)).is_err());
}
#[test]
fn malformed_frame_corpus() {
    for n in [0u32, MAX_FRAME as u32 + 1, u32::MAX] {
        assert_eq!(
            read_frame::<Request>(&n.to_be_bytes()[..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        )
    }
    let mut bad = serde_json::to_value(hello()).unwrap();
    bad["unknown"] = true.into();
    let mut raw = vec![];
    write_frame(&mut raw, &bad).unwrap();
    assert!(read_frame::<Request>(&raw[..]).is_err());
    assert!(read_frame::<Request>(&[0, 0, 0, 1, 255][..]).is_err());
    let mut seed = 1u64;
    for size in 1..=1024u32 {
        let mut frame = size.to_be_bytes().to_vec();
        for _ in 0..size {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            frame.push((seed >> 32) as u8)
        }
        assert!(read_frame::<Request>(&frame[..]).is_err());
    }
}
#[test]
fn negotiate_sequence_versions_and_correlation() {
    let r = hello();
    assert!(r.validate(0, None).is_ok());
    assert_eq!(r.validate(1, None), Err(Code::InvalidArgument));
    assert_eq!(negotiate(2, 3), Err(Code::InvalidArgument));
    assert_eq!(negotiate(1, 2), Ok(1));
    for deadline_ms in [0, 2001] {
        assert_eq!(
            Request {
                deadline_ms,
                ..r.clone()
            }
            .validate(0, None),
            Err(Code::InvalidArgument)
        );
    }
    let reply = Reply::for_request(&r, Outcome::Accepted);
    assert_eq!(reply.clone().correlate(&hello()), Err(Code::OutcomeUnknown));
    assert_eq!(reply.correlate(&r), Ok(Outcome::Accepted));
}
#[test]
fn reject_previous_owner_at_both_ends() {
    let lease = Lease {
        scope: Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        },
        sandbox: SandboxId::generate(),
        generation: Generation::FIRST,
        fence: Fence::FIRST,
    };
    let req = Request {
        sequence: 2,
        command: Command::Terminate { lease },
        ..hello()
    };
    assert!(req.validate(2, Some(lease)).is_ok());
    assert_eq!(
        req.validate(
            2,
            Some(Lease {
                fence: Fence::new(2).unwrap(),
                ..lease
            })
        ),
        Err(Code::StaleFence)
    );
    assert_eq!(
        req.validate(
            2,
            Some(Lease {
                generation: Generation::new(2).unwrap(),
                ..lease
            })
        ),
        Err(Code::StaleFence)
    );
}
#[cfg(target_os = "linux")]
#[test]
fn credentials_and_deadlines() {
    use std::time::{Duration, Instant};
    let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
    authenticate(&a, std::process::id()).unwrap();
    assert!(authenticate(&a, 0).is_err());
    let mut ch = Channel::new(a, Instant::now() + Duration::from_millis(15));
    assert!(read_frame::<Request>(&mut ch).is_err());
    ch.until(Instant::now());
    assert!(write_frame(&mut ch, &hello()).is_err());
}

#[cfg(unix)]
#[test]
fn final_frame_survives_peer_close_without_extending_the_deadline() {
    use std::{
        io::{ErrorKind, Read, Write},
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };
    let (client, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"orion").unwrap();
    drop(peer);
    let mut channel = orion_protocol::Channel::new(client, Instant::now());
    let mut body = [0; 5];
    assert_eq!(
        channel.read_exact(&mut body).unwrap_err().kind(),
        ErrorKind::TimedOut
    );
    channel.until(Instant::now() + Duration::from_secs(1));
    channel.read_exact(&mut body).unwrap();
    assert_eq!(&body, b"orion");
    assert_eq!(channel.read(&mut body).unwrap(), 0);
}
