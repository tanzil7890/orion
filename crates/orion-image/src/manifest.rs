//! Exact template identity. A tag, path or caller-provided URL cannot appear
//! anywhere in the signed preimage. The catalog owns publication state.
use orion_artifacts::{Descriptor, Digest, MediaType};
use orion_domain::{Capability, Limits, Scope};
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};

const LOCKS: &str = include_str!("../../../third_party/checksums/flash.sha256");
pub const MAX_ENVELOPE: usize = 16 * 1024;
pub const MAX_GUEST: u64 = 1536 * 1024;
pub const MAX_WARM: u64 = 48 * 1024 * 1024;

fn pin(name: &str) -> Result<Digest> {
    pinned(LOCKS, name)
}

pub(crate) fn sbom_pin() -> Result<Digest> {
    pinned(
        include_str!("../../../third_party/checksums/flash-sbom.sha256"),
        "sbom.json",
    )
}

fn pinned(checksums: &str, name: &str) -> Result<Digest> {
    let mut lines = checksums.lines().filter_map(|line| {
        let (digest, path) = line.split_once("  ")?;
        (name == path).then_some(digest)
    });
    let value = lines.next().ok_or(Code::IncompatibleTemplate)?;
    if lines.next().is_some() {
        return Err(Code::IncompatibleTemplate);
    }
    format!("sha256:{value}").parse()
}

pub fn guest_pin() -> Result<Digest> {
    pin("guest/orion-flash-guest")
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub component: Descriptor,
    pub guest_lock: Digest,
    pub host_lock: Digest,
    pub upstreams: Digest,
    pub source: Digest,
}

impl Image {
    fn pinned(size: u64) -> Result<Self> {
        if !(1..=MAX_GUEST).contains(&size) {
            return Err(Code::InvalidArgument);
        }
        Ok(Self {
            component: Descriptor::new(guest_pin()?, size, MediaType::Component)?,
            guest_lock: pin("guest/Cargo.lock")?,
            host_lock: pin("host/Cargo.lock")?,
            upstreams: Digest::of(include_bytes!("../../../third_party/upstreams.lock")),
            source: Digest::of(include_bytes!("../../../guests/flash-component/main.rs")),
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub sbom: Digest,
    pub provenance: Digest,
    pub vulnerabilities: Digest,
    pub compatibility: Digest,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub backend: String,
    pub adapter: String,
    pub abi: u32,
    pub host: String,
    pub architecture: String,
    pub channel: String,
    pub snapshot_kind: String,
    pub capabilities: Vec<Capability>,
    pub maximum_capabilities: Vec<Capability>,
    pub defaults: Limits,
    pub maximum: Limits,
}

impl Profile {
    fn development() -> Result<Self> {
        // Exactly the CPU and memory envelope exercised by the KVM probe.
        // No host filesystem, network, tool or credential capabilities.
        let defaults = Limits::new(1000, 384)?;
        Ok(Self {
            backend: "flash.v2".into(),
            adapter: "0.20.0".into(),
            abi: 2,
            host: "linux".into(),
            architecture: "x86_64".into(),
            channel: "private-development".into(),
            snapshot_kind: "tenant-empty-v1".into(),
            capabilities: vec![Capability::Script],
            maximum_capabilities: vec![Capability::Script],
            maximum: defaults.clone(),
            defaults,
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub scope: Scope,
    pub name: String,
    pub sequence: u64,
    pub profile: Profile,
    pub image: Image,
    pub snapshot: Descriptor,
    pub evidence: Evidence,
}

impl Manifest {
    pub fn new(
        scope: Scope,
        name: &str,
        sequence: u64,
        guest_size: u64,
        snapshot: Descriptor,
        evidence: Evidence,
    ) -> Result<Self> {
        let manifest = Self {
            version: 1,
            scope,
            name: name.into(),
            sequence,
            profile: Profile::development()?,
            image: Image::pinned(guest_size)?,
            snapshot,
            evidence,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<()> {
        let name = self.name.as_bytes();
        if !(1..=63).contains(&name.len())
            || !name[0].is_ascii_lowercase()
            || name.ends_with(b"-")
            || !name
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
            || !(1..=i32::MAX as u64).contains(&self.sequence)
        {
            return Err(Code::InvalidArgument);
        }
        let hashes = [
            self.evidence.sbom,
            self.evidence.provenance,
            self.evidence.vulnerabilities,
            self.evidence.compatibility,
            self.snapshot.digest(),
            self.image.component.digest(),
        ];
        if self.version != 1
            || self.profile != Profile::development()?
            || self.image != Image::pinned(self.image.component.size())?
            || self.evidence.sbom != sbom_pin()?
            || self.snapshot.media_type() != MediaType::WarmTemplate
            || self.snapshot.size() > MAX_WARM
            || hashes.iter().enumerate().any(|(i, d)| {
                d.as_bytes() == &[0; 32] || *d == Digest::of(&[]) || hashes[..i].contains(d)
            })
        {
            return Err(Code::IncompatibleTemplate);
        }
        Ok(())
    }
}
