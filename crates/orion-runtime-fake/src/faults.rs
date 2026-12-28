#[derive(Debug, Clone, Copy)]
pub enum Fault {
    Delay(u64),
    Crash,
    Malformed,
    LostActivation,
    StaleFence,
    Capacity,
}
