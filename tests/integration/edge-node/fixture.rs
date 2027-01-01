//! Shared inputs for portable integration tests and offline measurements.
use orion_crypto::route_token::{MAX_TTL_MS, Signer};
use orion_domain::{
    Fence, Generation, NodeId, OperationId, OrganizationId, ProjectId, RequestId, SandboxId, Scope,
};
use orion_edge::{Binding, Frame, Input, Request, Update, Verifier, auth::now_ms};
use orion_placement::{Lease, Resources};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use uuid::Uuid;

pub const SUBJECT: &str = "uid-60977";

pub fn binding() -> Binding {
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
        region: "local".into(),
        policy: [42; 32],
        revision: 1,
    }
}

pub fn signer() -> Signer {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    Signer::from_pkcs8(1, key.as_ref()).unwrap()
}

pub fn keys(issuer: &Signer) -> Verifier {
    Verifier::new(1, issuer.public()).unwrap()
}

pub fn update(issuer: &Signer, route: &Binding, revoked: bool) -> String {
    let issued_ms = now_ms().unwrap();
    issuer
        .publish(&Update {
            binding: route.clone(),
            revoked,
            issued_ms,
            expires_ms: issued_ms + MAX_TTL_MS,
        })
        .unwrap()
}

pub fn token(issuer: &Signer, route: &Binding) -> String {
    let now = now_ms().unwrap();
    issuer.issue(route, SUBJECT, now, now + MAX_TTL_MS).unwrap()
}

pub fn start(token: &str, window: usize) -> Request {
    Request {
        token: token.into(),
        frame: Frame {
            version: 1,
            exec_id: RequestId::generate(),
            resume_token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
            sequence: 1,
            ack_sequence: 0,
            event: Input::Start {
                component: "increment".into(),
                timeout_ms: 500,
                limit: 64,
                window,
            },
        },
    }
}
