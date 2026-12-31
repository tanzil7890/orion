//! Scoped, at-least-once delivery of committed control events.
mod dispatcher;
mod outbox;

pub use dispatcher::dispatch_once;
pub use outbox::{Claim, Delivery, Event, Outbox, Topic};
