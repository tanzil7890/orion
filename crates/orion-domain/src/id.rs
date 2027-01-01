use orion_errors::Code;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use uuid::{Uuid, Variant, Version};

macro_rules! id {
    ($name:ident,$prefix:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Uuid);
        impl $name {
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
        impl FromStr for $name {
            type Err = Code;
            fn from_str(s: &str) -> Result<Self, Code> {
                let text = s.strip_prefix($prefix).ok_or(Code::InvalidArgument)?;
                let id = Uuid::parse_str(text).map_err(|_| Code::InvalidArgument)?;
                if id.get_version() != Some(Version::SortRand)
                    || id.get_variant() != Variant::RFC4122
                    || id.to_string() != text
                {
                    return Err(Code::InvalidArgument);
                }
                Ok(Self(id))
            }
        }
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(|_| serde::de::Error::custom("invalid identifier"))
            }
        }
    };
}
id!(OrganizationId, "org_");
id!(ProjectId, "prj_");
id!(SandboxId, "sbx_");
id!(SnapshotId, "snp_");
id!(VolumeId, "vol_");
id!(NodeId, "nod_");
id!(OperationId, "op_");
id!(RequestId, "req_");
id!(RouteTokenId, "rtk_");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub org: OrganizationId,
    pub project: ProjectId,
}
