# 0036. Separate private client ingress from node forwarding

[ADR 0035](0035-private-routing-transport.md) requires a trusted forwarding
edge. A client allowed to execute a component must never acquire that
edge's authority. Support a second mutually authenticated channel only
for the enrolled development account. The Unix sockets remain available.

## Decision

Accept an explicit, numeric, private IPv4 or loopback address in the
debug-only `qualify-remote` command. Without that optional argument
there is no network ingress. Use a separate CA, keys, exact peer leaves
and TLS 1.3 with ALPN `orion.exec.v1`. Verify the edge as
`orion-edge.internal` and bind the client certificate for
`uid-60977.orion.internal` to the same principal as the private Unix
client. Disable tickets and early data. Release no credential or cursor
until the peer has proved its identity and returned the protocol greeting.

Use one bounded request per connection and the same gateway handler,
route verification, quotas and error vocabulary as Unix. Allow one second
each for handshake and frame input. The reply deadline is four seconds
from the ready greeting. Lookup and forwarding share at most 3.5 seconds
within this deadline. A cold miss cannot renew the budget. A lost reply
never authorizes another start. Resume by cursor
under the original grant. There is no network administrative interface.
The independent node repeats the scope, lease, fence and policy checks.

## Verification and rollback

Run `just test-edge` with TLS 1.3 Python and OpenSSL. Test each trust
boundary independently, including invalid roles, keys, pins, protocol
selection, slow inputs, invalid grants and denied control calls. The
isolated Linux job exercises both links with the database offline.
Stop issuing routes, drain, remove the optional bind and retire the
client pair to return to Unix ingress.

This channel assumes an operator-controlled private network and one
pre-enrolled account. It provides no public listener, identity issuance,
automated key rotation, fleet availability or G5 approval. Preserve the
release exclusions and the independent public service gates.
