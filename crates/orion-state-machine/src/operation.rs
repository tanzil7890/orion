use orion_domain::{Operation, State};
use orion_errors::{Code, Result};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Dispatch,
    Success,
    Failure(Code),
    Cancel,
    Uncertain,
}
/// After dispatch, cancellation is only a request. Resolve by inspection.
pub fn advance(op: &Operation, event: Event, now: u64) -> Result<Operation> {
    use Event::*;
    use State::*;
    let (state, error) = match (op.state, event) {
        (Pending, Dispatch) => (Running, None),
        (Pending, Cancel) => (Cancelled, None),
        (Running, Cancel | Uncertain | Failure(Code::OutcomeUnknown)) => {
            (Running, Some(Code::OutcomeUnknown))
        }
        (Running, Success) => (Succeeded, None),
        (Running, Failure(code)) => (Failed, Some(code)),
        _ => return Err(Code::Conflict),
    };
    Ok(Operation {
        state,
        error,
        updated_at: op.updated_at.max(now),
        ..op.clone()
    })
}
