use super::*;
use std::time::Duration;
#[test]
fn only_registered_schema_within_budget() {
    let mut p = Policy {
        project: orion_domain::ProjectId::generate(),
        version: 1,
        revision: 1,
        grants: vec![Grant::Tool],
        addresses: vec![],
        host: String::new(),
        port: 443,
        tool_digest: tool_digest(),
    };
    let input = serde_json::json!({"digest":tool_digest(),"text":"hello"}).to_string();
    let end = Instant::now() + Duration::from_secs(3);
    let r = Registry::default();
    assert_eq!(r.run(&p, &input, 100, end).unwrap(), r#"{"bytes":5}"#);
    assert!(r.run(&p, &input, 1, end).is_err());
    assert!(r.run(&p, &input, 100, Instant::now()).is_err());
    assert!(
        r.run(&p, &input.replace(&tool_digest(), "unknown"), 100, end)
            .is_err()
    );
    assert!(r.run(&p, &input.replace("text", "cmd"), 100, end).is_err());
    {
        let _lock = r.0.lock().unwrap();
        assert!(r.run(&p, &input, 100, end).is_err())
    }
    p.grants.clear();
    assert_eq!(r.run(&p, &input, 100, end), Err(Code::Forbidden))
}
