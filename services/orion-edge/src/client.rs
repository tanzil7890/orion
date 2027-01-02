//! Both transports authenticate the same enrolled test principal. Keep
//! administration, endpoint selection and credentials off the reply path.
use crate::{
    Request,
    proxy::{Backend, Gateway},
    wire::PRINCIPAL,
};
use orion_errors::{Code, Result};
use serde_json::{Value, json};
use std::time::Instant;

pub(crate) fn client_reply<B: Backend>(
    edge: &Gateway<B>,
    request: Result<Request>,
    until: Instant,
) -> Value {
    match request.and_then(|request| edge.handle_until(PRINCIPAL, request, until)) {
        Ok(batch) => json!({"batch":batch}),
        Err(code) => {
            let retry = match code {
                Code::ResourceExhausted => Some(1000),
                Code::Unavailable => Some(100),
                _ => None,
            };
            json!({"error":code,"retry_after_ms":retry})
        }
    }
}
