//! Bounded version 1 Flash streams. The authenticated channel owns framing.
//! Treat both the resume token and all input and output bytes as sensitive.
use crate::limits::*;
use orion_domain::RequestId;
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

pub use crate::{limits::MIN_TIMEOUT_MS, session::Sessions};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub version: u8,
    pub exec_id: RequestId,
    pub resume_token: String,
    pub sequence: u32,
    pub ack_sequence: u32,
    pub event: Input,
}

impl fmt::Debug for Frame {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("Frame")
            .field("exec_id", &self.exec_id)
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        component: String,
        timeout_ms: u64,
        limit: usize,
        window: usize,
    },
    Stdin {
        data: String,
        end: bool,
    },
    WindowUpdate {
        window: usize,
    },
    Resume {
        window: usize,
    },
    Heartbeat {},
    Cancel {},
    Close {},
}

impl Frame {
    pub fn is_start(&self) -> bool {
        matches!(self.event, Input::Start { .. })
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || !(1..=MAX_INPUT_SEQUENCE).contains(&self.sequence)
            || self.resume_token.len() != 64
            || !self
                .resume_token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || self.resume_token.bytes().all(|b| b == b'0')
        {
            return Err(Code::InvalidArgument);
        }
        match &self.event {
            Input::Start {
                component,
                timeout_ms,
                limit,
                window,
            } => {
                if self.sequence != 1
                    || self.ack_sequence != 0
                    || !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(timeout_ms)
                    || !(1..=MAX_OUTPUT).contains(limit)
                    || *window > MAX_OUTPUT
                {
                    return Err(Code::InvalidArgument);
                }
                if !matches!(
                    component.as_str(),
                    "read" | "identity" | "increment" | "echo" | "fail"
                ) {
                    return Err(Code::UnsupportedCapability);
                }
            }
            Input::Stdin { data, end } => {
                if data.len() > MAX_STDIN_BYTES {
                    return Err(Code::PayloadTooLarge);
                }
                if data.is_empty() && !end {
                    return Err(Code::InvalidArgument);
                }
            }
            Input::WindowUpdate { window } | Input::Resume { window } if *window > MAX_OUTPUT => {
                return Err(Code::InvalidArgument);
            }
            _ => {}
        }
        Ok(())
    }
}

/// Returned by the authenticated isolated worker adapter.
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub version: u8,
    pub exec_id: RequestId,
    pub next_sequence: u32,
    pub frames: Vec<ServerFrame>,
}

impl fmt::Debug for Batch {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("Batch")
            .field("exec_id", &self.exec_id)
            .field("next_sequence", &self.next_sequence)
            .field("count", &self.frames.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerFrame {
    pub sequence: u32,
    pub stream_id: u8,
    pub event: Event,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Status {
        state: State,
    },
    Stdout {
        data: String,
    },
    Stderr {
        data: String,
    },
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
        reason: Reason,
        started_ms: u64,
        ended_ms: u64,
        duration_us: u64,
        stdout_bytes: usize,
        stderr_bytes: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Started,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Exited,
    #[serde(untagged)]
    Error(Code),
}
