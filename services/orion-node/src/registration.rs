//! Self-tests may withdraw an operator-approved capability, never add one.
use orion_errors::{Code, Result};
use orion_placement::Node;

pub(crate) fn assess(approved: &Node, self_test: impl FnOnce(&Node) -> bool) -> Result<Node> {
    approved.validate()?;
    if !approved.kvm {
        return Err(Code::UnsupportedCapability);
    }
    let mut report = approved.clone();
    report.healthy &= self_test(approved);
    Ok(report)
}
