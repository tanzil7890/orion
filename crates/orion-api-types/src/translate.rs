use crate::{Capability, CreateSandbox, Profile};
use orion_domain as d;
use orion_errors::Code;

impl TryFrom<CreateSandbox> for d::SandboxSpec {
    type Error = Code;
    fn try_from(req: CreateSandbox) -> Result<Self, Code> {
        let profile = match req.profile {
            Profile::Auto => d::RuntimeProfile::Auto,
            Profile::Flash => d::RuntimeProfile::Flash,
            Profile::Light => d::RuntimeProfile::Light,
            Profile::Explore => d::RuntimeProfile::Explore,
        };
        let limits = req.resource_limits;
        let caps = req
            .required_capabilities
            .into_iter()
            .map(|c| match c {
                Capability::Script => d::Capability::Script,
                Capability::Process => d::Capability::Process,
                Capability::Pty => d::Capability::Pty,
                Capability::NetworkProxy => d::Capability::NetworkProxy,
                Capability::RawTcp => d::Capability::RawTcp,
                Capability::Filesystem => d::Capability::Filesystem,
                Capability::TemplateRewind => d::Capability::TemplateRewind,
                Capability::TemplateClone => d::Capability::TemplateClone,
                Capability::DurableCheckpoint => d::Capability::DurableCheckpoint,
                Capability::NamedVolume => d::Capability::NamedVolume,
                Capability::InboundPort => d::Capability::InboundPort,
            })
            .collect();
        d::SandboxSpec::new(
            profile,
            req.image_or_template_ref,
            d::Limits::new(limits.cpu_millis, limits.memory_mib)?,
            caps,
            req.labels,
        )
    }
}
