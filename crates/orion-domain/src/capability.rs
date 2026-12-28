use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeProfile {
    Auto,
    Flash,
    Light,
    Explore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Script,
    Process,
    Pty,
    NetworkProxy,
    RawTcp,
    Filesystem,
    TemplateRewind,
    TemplateClone,
    DurableCheckpoint,
    NamedVolume,
    InboundPort,
}
pub type RequiredCapabilities = std::collections::BTreeSet<Capability>;
