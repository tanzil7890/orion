use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

macro_rules! counter {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash,
        )]
        #[serde(transparent)]
        pub struct $name(NonZeroU64);
        impl $name {
            pub const FIRST: Self = Self(NonZeroU64::MIN);
            pub fn new(n: u64) -> Result<Self> {
                NonZeroU64::new(n).map(Self).ok_or(Code::InvalidArgument)
            }
            pub fn get(self) -> u64 {
                self.0.get()
            }
            pub fn next(self) -> Result<Self> {
                self.0
                    .checked_add(1)
                    .map(Self)
                    .ok_or(Code::ResourceExhausted)
            }
        }
    };
}
counter!(ResourceVersion);
counter!(Generation);
counter!(Fence);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, try_from = "UncheckedLimits")]
pub struct Limits {
    cpu_millis: u32,
    memory_mib: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UncheckedLimits {
    cpu_millis: u32,
    memory_mib: u32,
}
impl TryFrom<UncheckedLimits> for Limits {
    type Error = &'static str;
    fn try_from(l: UncheckedLimits) -> std::result::Result<Self, Self::Error> {
        Self::new(l.cpu_millis, l.memory_mib).map_err(|_| "invalid limits")
    }
}
impl Limits {
    pub fn cpu_millis(&self) -> u32 {
        self.cpu_millis
    }
    pub fn memory_mib(&self) -> u32 {
        self.memory_mib
    }

    pub fn new(cpu_millis: u32, memory_mib: u32) -> Result<Self> {
        if !(1..=4000).contains(&cpu_millis) || !(16..=4096).contains(&memory_mib) {
            return Err(Code::InvalidArgument);
        }
        Ok(Self {
            cpu_millis,
            memory_mib,
        })
    }
}
