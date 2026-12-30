use orion_domain::*;
use orion_errors::*;
use serde_json::{from_str, to_string};

#[test]
fn ids_counters_and_bounds() {
    let snapshot = SnapshotId::generate();
    let volume = VolumeId::generate();
    assert_eq!(snapshot.to_string().parse(), Ok(snapshot));
    assert_eq!(volume.to_string().parse(), Ok(volume));
    assert!(snapshot.to_string().starts_with("snp_"));
    assert!(volume.to_string().starts_with("vol_"));
    assert!(snapshot.to_string().parse::<VolumeId>().is_err());
    assert!(volume.to_string().parse::<SnapshotId>().is_err());
    let id = SandboxId::generate();
    assert_eq!(from_str::<SandboxId>(&to_string(&id).unwrap()).unwrap(), id);
    assert!(id.to_string().parse::<ProjectId>().is_err());
    for value in ["", "sbx_00000000-0000-4000-8000-000000000000", "sbx_123"] {
        assert!(value.parse::<SandboxId>().is_err());
    }
    assert!(from_str::<Fence>("0").is_err());
    assert_eq!(
        Generation::new(u64::MAX).unwrap().next(),
        Err(Code::ResourceExhausted)
    );
    assert_eq!(ResourceVersion::FIRST.next().unwrap().get(), 2);
    for (cpu, mem) in [(0, 16), (1, 0), (4001, 16), (1, u32::MAX)] {
        assert!(Limits::new(cpu, mem).is_err())
    }
    assert!(from_str::<Limits>(r#"{"cpu_millis":1,"memory_mib":0}"#).is_err());
}
#[test]
fn profile_and_capability_admission() {
    for p in ["auto", "flash", "light", "explore"] {
        let s = to_string(p).unwrap();
        assert_eq!(
            to_string(&from_str::<RuntimeProfile>(&s).unwrap()).unwrap(),
            s
        );
    }
    assert!(from_str::<RuntimeProfile>("\"fake\"").is_err());
    assert!(from_str::<Capability>("\"anything\"").is_err());
    let spec = |caps, name| {
        SandboxSpec::new(
            RuntimeProfile::Auto,
            name,
            Limits::new(100, 128).unwrap(),
            caps,
            Labels::new(),
        )
    };
    assert!(spec(vec![Capability::Pty], "dev.v1".into()).is_err());
    assert!(spec(vec![], "x".repeat(200)).is_err());
    assert!(spec(vec![Capability::Script; 2], "dev.v1".into()).is_err());
}
#[test]
fn unknown_effect_is_never_safe_to_retry() {
    let e = PublicError::new(Code::OutcomeUnknown, "req_example".into());
    let data = serde_json::to_value(e).unwrap();
    assert_eq!(data["code"], "outcome_unknown");
    assert_eq!(data["retryable"], false);
    assert!(data.get("cause").is_none());
}
