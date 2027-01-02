//! One request and response at a time on the authenticated service channel.
use crate::{Batch, Binding, Request};
use orion_errors::Result;
use serde::{Deserialize, Serialize};

/// Both development profiles serve the same dedicated local client UID.
/// A remote caller cannot choose the subject of a forwarded token.
pub(crate) const PRINCIPAL: &str = "uid-60977";

#[derive(Serialize, Deserialize)]
pub(crate) enum Hop {
    Lookup(Binding),
    Exec(Request),
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Reply {
    Record(Result<String>),
    Frames(Result<Batch>),
}
