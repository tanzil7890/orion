use serde::{Deserialize, Serialize};
/// Safe to serialize. Backend and credential details stay outside this type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    InvalidArgument,
    NotFound,
    Conflict,
    UnsupportedCapability,
    ResourceExhausted,
    DeadlineExceeded,
    OutcomeUnknown,
    Unavailable,
    Internal,
    Cancelled,
    IdempotencyKeyReused,
    PreconditionFailed,
    Unauthenticated,
    Forbidden,
    StaleFence,
    IncompatibleTemplate,
    PayloadTooLarge,
    MethodNotAllowed,
    UnsupportedMediaType,
}
impl Code {
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::ResourceExhausted | Self::Unavailable | Self::DeadlineExceeded
        )
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidArgument => "Invalid request.",
            Self::NotFound => "Resource not found.",
            Self::Conflict => "Operation conflicts with current state.",
            Self::UnsupportedCapability => "Requested capability is unavailable.",
            Self::ResourceExhausted => "Resource limit reached.",
            Self::DeadlineExceeded => "Deadline expired before dispatch.",
            Self::OutcomeUnknown => "Effect uncertain. Inspect the operation.",
            Self::Unavailable => "Service unavailable.",
            Self::Internal => "Internal error.",
            Self::Cancelled => "Cancelled before effect.",
            Self::IdempotencyKeyReused => "Key already used with different input.",
            Self::PreconditionFailed => "Resource version mismatch.",
            Self::Unauthenticated => "Authentication required.",
            Self::Forbidden => "Access denied.",
            Self::StaleFence => "Expired ownership.",
            Self::IncompatibleTemplate => "Template incompatible with profile.",
            Self::PayloadTooLarge => "Request body too large.",
            Self::MethodNotAllowed => "Method not allowed.",
            Self::UnsupportedMediaType => "Expected application/json.",
        }
    }
}
