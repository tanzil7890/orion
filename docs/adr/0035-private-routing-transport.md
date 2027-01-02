# 0035. Authenticate a private remote Flash node

The [local edge decision](0019-short-lived-route-tokens.md) authenticates
Unix peers by UID. A second kernel cannot trust another machine's UID.
Use a separate, opt-in `dev-remote` channel for an operator-enrolled pair.
Keep the client socket and administrative commands separate. Never expose
an administrative, database, runner or broker socket over the link.

## Decision

Pin a numeric private IPv4 or loopback endpoint and a node ID. Bind each
peer to its own private certificate directory with a single trust anchor,
leaf, PKCS#8 key and exact peer certificate. Use mutual TLS 1.3, chain
validation, server DNS identity `orion-node.internal`, leaf pinning and
ALPN `orion.route.v1`. Disable early data and resumption. Require the
node's authenticated confirmation before sending a route. Rotate this
test pair by provisioning new identities and replacing both endpoints.

Reuse the same bounded hop protocol, subject and gateway as the Unix
path. The dedicated edge represents only the enrolled test account.
The signed claim, policy, scope, generation, fence and independent lease
checks still apply at the node. Use one-second handshakes, bounded
connections and per-call deadlines. On uncertain delivery reconnect by
cursor. Never downgrade to plaintext or retry a mutation automatically.

## Dependency review

Use the maintained [Rustls](https://crates.io/crates/rustls/0.23.49)
0.23.49 stable line with only the standard library and the workspace's
existing ring provider. The transitive additions are rustls-pki-types
1.16.0 and rustls-webpki 0.103.17. [Cargo.lock](../../Cargo.lock) pins
the three registry checksums and the [generated notices](../../THIRD_PARTY_NOTICES.md)
record the permissive licenses. The provider's deprecation concerns
post-quantum support. This development channel makes no post-quantum
claim. Reassess provider support before production. Reject invalid
trust roots, identities, pins, purposes, protocol negotiation, unsafe
files and expired grants. Run the dependency policy and security scans.

The isolated workflow uses Ubuntu's distribution kernel, matching modules,
QEMU with KVM required, static BusyBox and cpio on the disposable test
runner. These are test infrastructure only. No customer workload enters
that Linux image. The edge and its probe run as different non-root users.
The private tap and node have no default route. A separate managed Flash
worker executes the component. No connection to an external service is
required for dispatch.

## Rollback and release

Stop issuing routes, drain the edge, withdraw old credentials, close the
listener and remove the private test network. The default qualification
edge still uses Unix sockets. Release builds reject the transport feature.
The engineering profile has no public mode. Hardware fleet failover,
public multi-tenant access, production identity and key custody, signed
releases, incident exercises and independent G5 security signoff remain
open under handbook sections 0 and 37.4.
