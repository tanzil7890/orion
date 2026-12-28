//! Non-admitting Orion Flash qualification contract.
//! No guest loader, production registration or fallback in the default graph.
mod backend;
mod config;
pub use backend::{Failure, request, verify_response};
pub use config::{MAX_ECHO, VERSION, check_platform};
