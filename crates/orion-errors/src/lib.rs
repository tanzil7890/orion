//! Orion's stable, transport-independent failure vocabulary.
mod code;
mod public;
pub use code::Code;
pub use public::PublicError;
/// Fallible operations never carry raw backend errors across this boundary.
pub type Result<T> = std::result::Result<T, Code>;
