//! Revalidate the local node on every control challenge. The trusted caller
//! provides the qualified slot self-test. Failed probes report unhealthy.
use crate::registration::assess;
use orion_domain::RequestId;
use orion_errors::Result;
use orion_placement::Node;
use orion_protocol::activation::{Report, Signer};

pub(crate) fn report(
    key: &Signer,
    approved: &Node,
    challenge: RequestId,
    self_test: impl FnOnce(&Node) -> bool,
) -> Result<(Vec<u8>, bool)> {
    let node = assess(approved, self_test)?;
    let healthy = node.healthy;
    Ok((key.sign(&Report { challenge, node })?, healthy))
}
