use orion_api_types::*;
use orion_domain::SandboxSpec;
use serde_json::{from_str, to_value};
const CREATE: &str = include_str!("../../../tests/contract/fixtures/v1/create.json");
#[test]
fn golden_request() {
    let wire: CreateSandbox = from_str(CREATE).unwrap();
    assert_eq!(
        to_value(&wire).unwrap(),
        from_str::<serde_json::Value>(CREATE).unwrap()
    );
    assert_eq!(SandboxSpec::try_from(wire).unwrap().template(), "dev.v1");
    for p in ["auto", "flash", "light", "explore"] {
        let req: CreateSandbox = from_str(&CREATE.replace("auto", p)).unwrap();
        assert_eq!(
            to_value(SandboxSpec::try_from(req).unwrap()).unwrap()["profile"],
            p
        );
    }
}
#[test]
fn reject_malformed_requests() {
    for s in [
        CREATE.replace("auto", "fake"),
        CREATE.replace("script", "unknown"),
        CREATE.replace("profile", "typo"),
        CREATE.replacen('{', "{\"extra\":true,", 1),
    ] {
        assert!(from_str::<CreateSandbox>(&s).is_err());
    }
    let wire: CreateSandbox = from_str(&CREATE.replace("250", "0")).unwrap();
    assert!(SandboxSpec::try_from(wire).is_err());
}
