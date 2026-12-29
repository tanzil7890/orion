//! Fixed host tool registry. One invocation per active sandbox.
#![cfg(target_os = "linux")]
use orion_errors::{Code, Result};
use orion_policy::{Grant, Policy, tool_digest};
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Instant};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    digest: String,
    text: String,
}
#[derive(Serialize)]
struct Count {
    bytes: u16,
}
#[derive(Default)]
pub struct Registry(Mutex<()>);
impl Registry {
    pub fn run(&self, p: &Policy, input: &str, max: usize, end: Instant) -> Result<String> {
        let _guard = self.0.try_lock().map_err(|_| Code::ResourceExhausted)?;
        p.authorize(Grant::Tool)?;
        if Instant::now() >= end {
            return Err(Code::DeadlineExceeded);
        }
        if input.len() > 2048 {
            return Err(Code::PayloadTooLarge);
        }
        let data: Input = serde_json::from_str(input).map_err(|_| Code::InvalidArgument)?;
        if data.digest != p.tool_digest || data.digest != tool_digest() {
            return Err(Code::Forbidden);
        }
        let bytes = u16::try_from(data.text.len())
            .ok()
            .filter(|n| *n <= 1024)
            .ok_or(Code::InvalidArgument)?;
        let out = serde_json::to_string(&Count { bytes }).map_err(|_| Code::Internal)?;
        if out.len() > max {
            return Err(Code::ResourceExhausted);
        }
        if Instant::now() >= end {
            return Err(Code::DeadlineExceeded);
        }
        Ok(out)
    }
}
#[cfg(test)]
#[path = "../../../tests/conformance/capabilities/tool.rs"]
mod tests;
