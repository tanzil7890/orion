//! Transactional metadata adapter. Its caller supplies an authenticated scope.
//! No network execution or VM commands are issued under a database lock.
#[cfg(feature = "dev-model")]
pub mod catalog;
mod idempotency;
mod leases;
mod migration;
#[cfg(feature = "dev-model")]
pub mod model;
mod models;
pub mod nodes;
mod operations;
mod outbox;
mod pages;
mod placement;
mod pool;
mod repository;

pub use leases::{Lease, Reservation, RouteWindow};
pub use migration::{LATEST, migrate, provision};
pub use models::Sandbox;
pub use operations::{Entry, Reason};
pub use placement::register_node;
pub use pool::Pool;
pub use repository::Repository;

use orion_errors::Code;
use postgres::error::SqlState;

fn database(error: postgres::Error) -> Code {
    match error.code() {
        Some(&SqlState::UNIQUE_VIOLATION) => Code::Conflict,
        Some(&SqlState::FOREIGN_KEY_VIOLATION) => Code::NotFound,
        Some(&SqlState::INSUFFICIENT_PRIVILEGE) => Code::Forbidden,
        Some(&SqlState::QUERY_CANCELED | &SqlState::LOCK_NOT_AVAILABLE) => Code::DeadlineExceeded,
        Some(&SqlState::CHECK_VIOLATION | &SqlState::NUMERIC_VALUE_OUT_OF_RANGE) => {
            Code::InvalidArgument
        }
        _ => Code::Unavailable,
    }
}

// The server may have committed before its acknowledgment was lost.
fn commit(error: postgres::Error) -> Code {
    match error.code() {
        // Only explicit rollback or integrity failure establishes no commit.
        Some(code)
            if code.code().starts_with("23")
                || matches!(code.code(), "40001" | "40P01" | "40000") =>
        {
            database(error)
        }
        _ => Code::OutcomeUnknown,
    }
}

const LIMITS: &str = "SET LOCAL search_path = pg_catalog;
    SET LOCAL lock_timeout = '2s';
    SET LOCAL statement_timeout = '5s';
    SET LOCAL idle_in_transaction_session_timeout = '10s';";
