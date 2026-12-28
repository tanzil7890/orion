use orion_domain::*;
use orion_errors::{Code, Result};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Flash,
    Light,
    Explore,
    Development,
}
pub struct Registration {
    pub template: &'static str,
    pub kind: BackendKind,
    pub capabilities: RequiredCapabilities,
}
impl Registration {
    /// A single published revision, selected before dispatch. No fallback on failure.
    pub fn admit(&self, spec: &SandboxSpec) -> Result<BackendKind> {
        use {BackendKind::*, RuntimeProfile as P};
        if spec.template() != self.template
            || !matches!(
                (spec.profile(), self.kind),
                (P::Auto, Flash | Explore | Development)
                    | (P::Flash, Flash)
                    | (P::Explore, Explore)
                    | (P::Light, Light)
            )
        {
            return Err(Code::IncompatibleTemplate);
        }
        if !spec.required().is_subset(&self.capabilities) {
            return Err(Code::UnsupportedCapability);
        }
        Ok(self.kind)
    }
}
