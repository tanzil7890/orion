//! Pure, fenced transitions. Callers supply both authorization and time.
mod operation;
mod sandbox;
mod transition;
pub use operation::{Event, advance};
pub use sandbox::Lifecycle;
pub use transition::legal;
