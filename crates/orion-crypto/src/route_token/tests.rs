use super::*;
use orion_domain::{Fence, Generation, NodeId, OperationId, OrganizationId, ProjectId, SandboxId};
use orion_placement::Resources;
use ring::rand::SystemRandom;
use uuid::Uuid;

fn signer(kid: u32) -> Signer {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    Signer::from_pkcs8(kid, key.as_ref()).unwrap()
}

fn binding() -> Binding {
    Binding {
        scope: Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        },
        lease: Lease {
            id: Uuid::new_v4(),
            operation: OperationId::generate(),
            sandbox: SandboxId::generate(),
            node: NodeId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST.next().unwrap(),
            resources: Resources {
                cpu_millis: 1000,
                memory_mib: 384,
                disk_mib: 128,
                slots: 1,
            },
        },
        region: "us-east".into(),
        policy: [42; 32],
        revision: 12,
    }
}

#[test]
fn signatures_bind_distinct_token_and_directory_domains() -> Result<()> {
    let issuer = signer(1);
    let keys = Verifier::new(1, issuer.public())?;
    let route = binding();
    let token = issuer.issue(&route, "uid-60977", 1, 10001)?;
    let claims = keys.verify(&token, 1)?;
    assert_eq!(
        (claims.binding, claims.subject.as_str()),
        (route.clone(), "uid-60977")
    );
    let next = issuer.issue(&route, "uid-60977", 1, 10001)?;
    assert_ne!(claims.jti, keys.verify(&next, 1)?.jti);
    assert_eq!(keys.update(&token, 1), Err(Code::Unauthenticated));
    for revoked in [false, true] {
        let item = Update {
            binding: route.clone(),
            revoked,
            issued_ms: 1,
            expires_ms: 10001,
        };
        let wire = issuer.publish(&item)?;
        assert_eq!(keys.verify(&wire, 1), Err(Code::Unauthenticated));
        assert_eq!(keys.update(&wire, 10000)?, item);
        assert_eq!(keys.update(&wire, 10001), Err(Code::DeadlineExceeded));
    }
    Ok(())
}

#[test]
fn signature_alone_cannot_change_subject_audience_actions_or_lifetime() -> Result<()> {
    let issuer = signer(1);
    let keys = Verifier::new(1, issuer.public())?;
    let valid = issuer.issue(&binding(), "uid-60977", 50, 10050)?;
    assert_eq!(keys.verify(&valid, 49), Err(Code::DeadlineExceeded));
    assert_eq!(keys.verify(&valid, 10050), Err(Code::DeadlineExceeded));
    let original = keys.verify(&valid, 50)?;
    for field in [
        "iss",
        "aud",
        "allowed_actions",
        "subject",
        "revision",
        "policy",
        "expires",
    ] {
        let mut claims = original.clone();
        match field {
            "iss" => claims.iss = "node".into(),
            "aud" => claims.aud = "orion-control".into(),
            "allowed_actions" => claims.allowed_actions = ["stop".into()],
            "subject" => claims.subject = "uid 60977".into(),
            "revision" => claims.binding.revision = 0,
            "policy" => claims.binding.policy = [0; 32],
            _ => claims.expires_ms += 1,
        }
        assert!(
            keys.verify(&issuer.sign(EXEC, &claims)?, 50).is_err(),
            "{field}"
        );
    }
    for (issue, end) in [(10, 9), (10, 10), (10, 10011), (u64::MAX, 1)] {
        assert_eq!(
            issuer.issue(&binding(), "a", issue, end),
            Err(Code::DeadlineExceeded)
        );
    }
    Ok(())
}

#[test]
fn signed_payload_is_bounded_and_every_wire_byte_is_authenticated() -> Result<()> {
    let issuer = signer(1);
    let keys = Verifier::new(1, issuer.public())?;
    let mut route = binding();
    route.region = "a".repeat(128);
    route.policy = [255; 32];
    let wire = issuer.issue(&route, &"b".repeat(128), 1, 10)?;
    assert_eq!(keys.verify(&wire, 1)?.binding, route);
    for invalid in [
        "",
        &wire[..127],
        &wire.to_uppercase(),
        &"0".repeat(MAX_ENVELOPE + 2),
    ] {
        assert!(keys.verify(invalid, 1).is_err());
    }
    for pos in [0, SIGNATURE, SIGNATURE + 4, wire.len() / 2 - 1] {
        let mut data = hex::decode(&wire).unwrap();
        data[pos] ^= 1;
        assert_eq!(
            keys.verify(&hex::encode(data), 1),
            Err(Code::Unauthenticated)
        );
    }
    route.lease.resources.slots = 2;
    assert_eq!(issuer.issue(&route, "a", 1, 10), Err(Code::InvalidArgument));
    Ok(())
}

#[test]
fn bounded_key_rotation_allows_overlap_then_rejects_retired_ids() -> Result<()> {
    let old = signer(1);
    let new = signer(2);
    let mut keys = Verifier::new(1, old.public())?;
    let past = old.issue(&binding(), "user", 10, 20)?;
    let present = new.issue(&binding(), "user", 10, 20)?;
    assert_eq!(keys.verify(&present, 10), Err(Code::Unauthenticated));
    assert_eq!(keys.rotate(1, new.public()), Err(Code::InvalidArgument));
    keys.rotate(2, new.public())?;
    keys.verify(&past, 10)?;
    keys.verify(&present, 10)?;
    keys.retire(1)?;
    assert_eq!(keys.rotate(1, old.public()), Err(Code::InvalidArgument));
    assert_eq!(keys.verify(&past, 10), Err(Code::Unauthenticated));
    keys.verify(&present, 10)?;
    for kid in 3..=5 {
        keys.rotate(kid, signer(kid).public())?;
    }
    assert_eq!(
        keys.rotate(6, signer(6).public()),
        Err(Code::ResourceExhausted)
    );
    Ok(())
}
