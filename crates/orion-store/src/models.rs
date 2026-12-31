//! Decode stored data through the same validation as new control requests.
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_state_machine::Lifecycle;
use postgres::{Row, types::FromSqlOwned};
use serde::Deserialize;
use serde_json::Value;
use uuid::{Uuid, Variant, Version};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandbox {
    pub spec: SandboxSpec,
    pub lifecycle: Lifecycle,
    pub template_digest: [u8; 32],
    pub assigned_node: Option<NodeId>,
    pub assignment_generation: Option<Generation>,
}

// SQL codes are part of the schema. Never cast Rust enum discriminants.
macro_rules! codec {
    ($encode:ident, $decode:ident, $ty:ident { $($variant:ident = $n:literal),+ }) => {
        pub(crate) fn $encode(value: $ty) -> i16 {
            match value {
                $($ty::$variant => $n,)+
            }
        }
        pub(crate) fn $decode(n: i16) -> Result<$ty> {
            match n {
                $($n => Ok($ty::$variant),)+
                _ => Err(Code::Internal),
            }
        }
    };
}

codec!(desired, read_desired, Desired {
    Running = 1, Hibernated = 2, Stopped = 3, Deleted = 4
});
codec!(phase, read_phase, Phase {
    Pending = 1, Placing = 2, Starting = 3, Ready = 4, Busy = 5,
    Hibernating = 6, Hibernated = 7, Resuming = 8, Stopping = 9,
    Stopped = 10, Failed = 11, Deleting = 12, Deleted = 13
});
codec!(profile, read_profile, RuntimeProfile {
    Auto = 1, Flash = 2, Light = 3, Explore = 4
});
codec!(kind, read_kind, Kind {
    Create = 1, Hibernate = 2, Resume = 3, Delete = 4
});
codec!(state, read_state, State {
    Pending = 1, Running = 2, Succeeded = 3, Failed = 4, Cancelled = 5
});

pub(crate) fn uuid(id: impl std::fmt::Display) -> Result<Uuid> {
    let text = id.to_string();
    let (prefix, raw) = text.split_once('_').ok_or(Code::Internal)?;
    let value = Uuid::parse_str(raw).map_err(|_| Code::Internal)?;
    if !matches!(prefix, "org" | "prj" | "sbx" | "op" | "nod" | "req")
        || value.get_variant() != Variant::RFC4122
        || value.get_version() != Some(Version::SortRand)
        || value.to_string() != raw
    {
        return Err(Code::Internal);
    }
    Ok(value)
}

pub(crate) fn code(value: Code) -> Result<String> {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => Ok(s),
        _ => Err(Code::Internal),
    }
}

fn field<T: FromSqlOwned>(row: &Row, name: &str) -> Result<T> {
    row.try_get(name).map_err(|_| Code::Internal)
}

fn unsigned(n: i64) -> Result<u64> {
    n.try_into().map_err(|_| Code::Internal)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSpec {
    profile: RuntimeProfile,
    image_or_template_ref: String,
    resource_limits: Limits,
    required_capabilities: Vec<Capability>,
    labels: Labels,
}

fn read_spec(json: Value, profile: RuntimeProfile) -> Result<SandboxSpec> {
    let raw: StoredSpec = serde_json::from_value(json).map_err(|_| Code::Internal)?;
    if raw.profile != profile || !raw.required_capabilities.is_sorted() {
        return Err(Code::Internal);
    }
    SandboxSpec::new(
        profile,
        raw.image_or_template_ref,
        raw.resource_limits,
        raw.required_capabilities,
        raw.labels,
    )
    .map_err(|_| Code::Internal)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCondition {
    reason: Code,
    observed_generation: Generation,
    transitioned_at: u64,
}

fn read_status(
    json: Value,
    phase: Phase,
    observed: i64,
    metadata: &Metadata,
) -> Result<SandboxStatus> {
    let observed_generation = match observed {
        0 => None,
        n => Some(Generation::new(unsigned(n)?).map_err(|_| Code::Internal)?),
    };
    if observed_generation > Some(metadata.generation)
        || observed_generation.is_none() != (phase == Phase::Pending)
    {
        return Err(Code::Internal);
    }
    let stored: Vec<StoredCondition> =
        serde_json::from_value(json.get("conditions").ok_or(Code::Internal)?.clone())
            .map_err(|_| Code::Internal)?;
    let mut conditions = Vec::with_capacity(stored.len());
    for entry in stored {
        if entry.observed_generation > metadata.generation
            || !(metadata.created_at..=metadata.updated_at).contains(&entry.transitioned_at)
        {
            return Err(Code::Internal);
        }
        conditions.push(Condition {
            reason: entry.reason,
            observed_generation: entry.observed_generation,
            transitioned_at: entry.transitioned_at,
        });
    }
    let status = SandboxStatus {
        phase,
        observed_generation,
        conditions,
    };
    // Cross-check the indexed columns and reject unsupported status extensions.
    if serde_json::to_value(&status).map_err(|_| Code::Internal)? != json {
        return Err(Code::Internal);
    }
    Ok(status)
}

pub(crate) fn sandbox(row: &Row) -> Result<Sandbox> {
    let metadata = Metadata {
        id: format!("sbx_{}", field::<Uuid>(row, "id")?)
            .parse()
            .map_err(|_| Code::Internal)?,
        generation: Generation::new(unsigned(field(row, "generation")?)?)
            .map_err(|_| Code::Internal)?,
        resource_version: ResourceVersion::new(unsigned(field(row, "resource_version")?)?)
            .map_err(|_| Code::Internal)?,
        created_at: unsigned(field(row, "created_ms")?)?,
        updated_at: unsigned(field(row, "updated_ms")?)?,
        deleted_at: field::<Option<i64>>(row, "deleted_ms")?
            .map(unsigned)
            .transpose()?,
    };
    let desired_state = read_desired(field(row, "desired_state")?)?;
    let phase = read_phase(field(row, "phase")?)?;
    if metadata.generation.get() > metadata.resource_version.get()
        || metadata.created_at > metadata.updated_at
        || metadata.deleted_at.is_some() != (phase == Phase::Deleted)
        || metadata
            .deleted_at
            .is_some_and(|at| at != metadata.updated_at)
        || (matches!(phase, Phase::Deleting | Phase::Deleted) && desired_state != Desired::Deleted)
    {
        return Err(Code::Internal);
    }
    let status = read_status(
        field(row, "status")?,
        phase,
        field(row, "observed_generation")?,
        &metadata,
    )?;
    let assigned_node = field::<Option<Uuid>>(row, "assigned_node_id")?
        .map(|id| format!("nod_{id}").parse())
        .transpose()
        .map_err(|_| Code::Internal)?;
    let assignment_generation = field::<Option<i64>>(row, "assignment_generation")?
        .map(|n| Generation::new(unsigned(n)?))
        .transpose()
        .map_err(|_| Code::Internal)?;
    if assigned_node.is_some() {
        let assigned = assignment_generation.ok_or(Code::PreconditionFailed)?;
        // Keep the original lease identity until withdrawal completes.
        let valid = if matches!(desired_state, Desired::Stopped | Desired::Hibernated) {
            matches!(
                (desired_state, phase),
                (Desired::Stopped, Phase::Stopping) | (Desired::Hibernated, Phase::Hibernating)
            ) && status.observed_generation == Some(metadata.generation)
                && assigned.next()? == metadata.generation
        } else {
            assigned == metadata.generation
        };
        if !valid {
            return Err(Code::PreconditionFailed);
        }
    }
    Ok(Sandbox {
        assigned_node,
        assignment_generation,
        spec: read_spec(
            field(row, "spec")?,
            read_profile(field(row, "runtime_profile")?)?,
        )?,
        lifecycle: Lifecycle {
            metadata,
            desired_state,
            status,
            fence: Fence::new(unsigned(field(row, "fencing_token")?)?)
                .map_err(|_| Code::Internal)?,
        },
        template_digest: field::<Vec<u8>>(row, "template_digest")?
            .try_into()
            .map_err(|_| Code::Internal)?,
    })
}

pub(crate) fn read_error(state: State, text: Option<String>) -> Result<Option<Code>> {
    let error = text
        .map(|s| serde_json::from_value(Value::String(s)))
        .transpose()
        .map_err(|_| Code::Internal)?;
    match (state, error) {
        (State::Running, Some(Code::OutcomeUnknown)) => Ok(error),
        (State::Failed, Some(reason)) if reason != Code::OutcomeUnknown => Ok(error),
        (State::Pending | State::Running | State::Succeeded | State::Cancelled, None) => Ok(None),
        _ => Err(Code::Internal),
    }
}

pub(crate) fn operation(row: &Row) -> Result<Operation> {
    let state = read_state(field(row, "state")?)?;
    let created_at = unsigned(field(row, "created_ms")?)?;
    let updated_at = unsigned(field(row, "updated_ms")?)?;
    if created_at > updated_at {
        return Err(Code::Internal);
    }
    Ok(Operation {
        id: format!("op_{}", field::<Uuid>(row, "id")?)
            .parse()
            .map_err(|_| Code::Internal)?,
        resource_id: format!("sbx_{}", field::<Uuid>(row, "sandbox_id")?)
            .parse()
            .map_err(|_| Code::Internal)?,
        kind: read_kind(field(row, "kind")?)?,
        state,
        error: read_error(state, field(row, "error_code")?)?,
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sql_codes_are_stable_and_unknown_values_fail_closed() {
        for n in 1..=13 {
            assert_eq!(phase(read_phase(n).unwrap()), n);
        }
        assert_eq!(read_phase(4), Ok(Phase::Ready));
        assert_eq!(read_phase(13), Ok(Phase::Deleted));
        assert_eq!(desired(Desired::Deleted), 4);
        assert_eq!(profile(RuntimeProfile::Flash), 2);
        assert_eq!(kind(Kind::Resume), 3);
        assert_eq!(state(State::Cancelled), 5);
        assert_eq!(read_phase(14), Err(Code::Internal));
        assert_eq!(read_desired(-1), Err(Code::Internal));
        assert_eq!(read_profile(0), Err(Code::Internal));
        assert_eq!(read_kind(5), Err(Code::Internal));
        assert_eq!(read_state(6), Err(Code::Internal));
        assert_eq!(unsigned(-1), Err(Code::Internal));
        let id = SandboxId::generate();
        assert_eq!(format!("sbx_{}", uuid(id).unwrap()), id.to_string());
        assert_eq!(uuid(format!("sbx_{}", Uuid::nil())), Err(Code::Internal));
    }

    #[test]
    fn hydrate_only_valid_specs_matching_the_indexed_profile() {
        let spec = SandboxSpec::new(
            RuntimeProfile::Auto,
            "dev.v1".into(),
            Limits::new(100, 64).unwrap(),
            vec![Capability::Script],
            Labels::new(),
        )
        .unwrap();
        let mut value = json!(spec);
        assert_eq!(read_spec(value.clone(), RuntimeProfile::Auto), Ok(spec));
        assert_eq!(
            read_spec(value.clone(), RuntimeProfile::Flash),
            Err(Code::Internal)
        );
        value["required_capabilities"] = json!(["pty"]);
        assert_eq!(read_spec(value, RuntimeProfile::Auto), Err(Code::Internal));
    }

    #[test]
    fn reject_divergent_status_and_future_observations() {
        let start = Lifecycle::new(SandboxId::generate(), 1);
        let json = json!(start.status);
        assert_eq!(
            read_status(json.clone(), Phase::Pending, 0, &start.metadata),
            Ok(start.status.clone())
        );
        assert_eq!(
            read_status(json, Phase::Starting, 1, &start.metadata),
            Err(Code::Internal)
        );
        let failed = start
            .fail(Generation::FIRST, Fence::FIRST, Code::Unavailable, 2)
            .unwrap();
        let mut json = json!(failed.status);
        assert_eq!(
            read_status(json.clone(), Phase::Failed, 1, &failed.metadata),
            Ok(failed.status)
        );
        json["conditions"][0]["observed_generation"] = json!(2);
        assert_eq!(
            read_status(json, Phase::Failed, 1, &failed.metadata),
            Err(Code::Internal)
        );
    }

    #[test]
    fn uncertain_effects_cannot_be_stored_as_terminal_failures() {
        let error = code(Code::OutcomeUnknown).unwrap();
        assert_eq!(error, "outcome_unknown");
        assert_eq!(
            read_error(State::Running, Some(error.clone())),
            Ok(Some(Code::OutcomeUnknown))
        );
        assert_eq!(read_error(State::Failed, Some(error)), Err(Code::Internal));
        assert_eq!(
            read_error(State::Running, Some("unknown".into())),
            Err(Code::Internal)
        );
        assert_eq!(read_error(State::Failed, None), Err(Code::Internal));
    }
}
