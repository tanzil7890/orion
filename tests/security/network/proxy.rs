use super::*;
use orion_domain::ProjectId;
fn policy() -> Policy {
    Policy {
        project: ProjectId::generate(),
        version: 1,
        revision: 1,
        grants: vec![Grant::Fetch],
        addresses: vec!["93.184.216.34".parse().unwrap()],
        host: "example.com".into(),
        port: 443,
        tool_digest: String::new(),
    }
}
const URL: &str = "https://example.com/";
#[test]
fn validate_every_record() {
    let mut p = policy();
    let good = p.addresses[0];
    assert_eq!(destination(&p, URL, &[good], &[]), Ok(good));
    assert!(destination(&p, URL, &[good], &[good]).is_err());
    for v in [
        "::",
        "::1",
        "::ffff:8.8.8.8",
        "fc00::42",
        "fe80::1",
        "2002::1",
        "2001:db8::9",
        "64:ff9b::1",
        "127.0.0.1",
        "169.254.169.254",
        "10.1.1.1",
        "100.64.1.2",
        "0.0.0.0",
        "192.168.7.1",
        "172.24.0.1",
        "224.1.2.3",
        "168.63.129.16",
    ] {
        let bad = v.parse().unwrap();
        p.addresses = vec![good, bad];
        assert!(destination(&p, URL, &[bad], &[]).is_err(), "{v}");
        assert!(destination(&p, URL, &[good, bad], &[]).is_err());
    }
    assert!(destination(&p, URL, &["8.8.8.8".parse().unwrap()], &[]).is_err());
}
#[test]
fn redirects_and_limits() {
    let p = policy();
    for bad in [
        "http://example.com/",
        "https://example.com:443/",
        "https://example.com@localhost/",
        "https://127.0.0.1/",
        "https://example.com/%00",
        "https://example.com.evil/",
    ] {
        let mut m = Meter {
            sandbox: SandboxId::generate(),
            exec: RequestId::generate(),
            connections: 0,
            bytes: 0,
        };
        let result = request(
            &p,
            URL,
            2,
            Instant::now() + std::time::Duration::from_secs(1),
            &mut m,
            &[],
            |_, _, _, _, _| {
                Ok(Response {
                    body: vec![],
                    location: Some(bad.into()),
                })
            },
        );
        assert_eq!(result, Err(Code::Forbidden));
        assert_eq!(m.connections, 1)
    }
    let mut m = Meter {
        sandbox: SandboxId::generate(),
        exec: RequestId::generate(),
        connections: 0,
        bytes: 0,
    };
    assert_eq!(
        request(
            &p,
            URL,
            2,
            Instant::now() + std::time::Duration::from_secs(1),
            &mut m,
            &[],
            |_, _, _, _, _| Ok(Response {
                body: vec![1; 3],
                location: None
            })
        ),
        Err(Code::ResourceExhausted)
    )
}
