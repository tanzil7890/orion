//! One Flash invocation per stream. Reserve the complete worst-case output
//! before dispatch. Node pressure rejects new starts, never a live cursor.
pub const MAX_STDIN_BYTES: usize = 128;
pub const MAX_OUTPUT: usize = 256;
pub const CHUNK: usize = 16;
pub const MAX_TIMEOUT_MS: u64 = 3000;
pub const MIN_TIMEOUT_MS: u64 = 10;
pub const MAX_SESSIONS: usize = 256;
pub const MAX_HISTORY: usize = 4096;
pub const MAX_INPUT_SEQUENCE: u32 = 4096;
pub const REPLAY_SECS: u64 = 10;
pub const HISTORY_SECS: u64 = 30;
