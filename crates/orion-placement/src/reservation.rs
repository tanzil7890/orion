use crate::Rejection;
use orion_domain::{Fence, Generation, NodeId, OperationId, SandboxId};
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub id: Uuid,
    pub operation: OperationId,
    pub sandbox: SandboxId,
    pub node: NodeId,
    pub generation: Generation,
    pub fence: Fence,
    pub resources: Resources,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    pub cpu_millis: u32,
    pub memory_mib: u32,
    pub disk_mib: u32,
    pub slots: u32,
}

impl Resources {
    /// Capacity counters must be positive and representable as SQL integers.
    /// Current usage may start at zero.
    pub fn validate(&self) -> Result<()> {
        if [self.cpu_millis, self.memory_mib, self.disk_mib, self.slots]
            .into_iter()
            .all(|n| (1..=i32::MAX as u32).contains(&n))
        {
            Ok(())
        } else {
            Err(Code::InvalidArgument)
        }
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            cpu_millis: self.cpu_millis.checked_add(other.cpu_millis)?,
            memory_mib: self.memory_mib.checked_add(other.memory_mib)?,
            disk_mib: self.disk_mib.checked_add(other.disk_mib)?,
            slots: self.slots.checked_add(other.slots)?,
        })
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        Some(Self {
            cpu_millis: self.cpu_millis.checked_sub(other.cpu_millis)?,
            memory_mib: self.memory_mib.checked_sub(other.memory_mib)?,
            disk_mib: self.disk_mib.checked_sub(other.disk_mib)?,
            slots: self.slots.checked_sub(other.slots)?,
        })
    }

    pub fn fits(self, demand: Self) -> bool {
        self.checked_sub(demand).is_some()
    }

    pub(crate) fn reserve(self, used: Self, demand: Self) -> std::result::Result<Self, Rejection> {
        let free = self.checked_sub(used).ok_or(Rejection::Accounting)?;
        if demand.cpu_millis > free.cpu_millis {
            return Err(Rejection::Cpu);
        }
        if demand.memory_mib > free.memory_mib {
            return Err(Rejection::Memory);
        }
        if demand.disk_mib > free.disk_mib {
            return Err(Rejection::Disk);
        }
        if demand.slots > free.slots {
            return Err(Rejection::Slots);
        }
        free.checked_sub(demand).ok_or(Rejection::Accounting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_cannot_wrap_or_saturate() {
        let one = Resources {
            cpu_millis: 500,
            memory_mib: 128,
            disk_mib: 5,
            slots: 1,
        };
        let total = one.checked_add(one).unwrap();
        assert!(total.fits(one));
        assert!(!one.fits(total));
        assert_eq!(total.checked_sub(one), Some(one));
        assert_eq!(one.checked_sub(total), None);
        assert_eq!(one.reserve(total, one), Err(Rejection::Accounting));
        let full = Resources {
            slots: u32::MAX,
            ..one
        };
        assert_eq!(full.checked_add(one), None);
        assert_eq!(full.validate(), Err(Code::InvalidArgument));
        assert_eq!(Resources::default().validate(), Err(Code::InvalidArgument));
    }
}
