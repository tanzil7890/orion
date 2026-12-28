use super::Code;
use serde::Serialize;

#[derive(Serialize)]
pub struct PublicError {
    code: Code,
    message: &'static str,
    retryable: bool,
    request_id: String,
    details: [(); 0],
}
impl PublicError {
    pub fn new(code: Code, request_id: String) -> Self {
        Self {
            code,
            message: code.message(),
            retryable: code.retryable(),
            request_id,
            details: [],
        }
    }
}
