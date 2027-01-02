# 0033. Add an authenticated Apple development endpoint

[ADR 0013](0013-native-apple-development.md) keeps Apple hardware access
in the signed, one-use launcher. Reuse that path to let a trusted developer
exercise Wasm from a loopback HTTP client. The existing lifecycle API
retains its modeled behavior. It has no permission to select this launcher.

## Decision

`just flash-mac-serve` checks a native, unprivileged developer session,
locks the checkout's Flash build, verifies the pinned ARM64 image and signs
a private copy of the host. Require a real guest self-test before listening.
Use only IPv4 loopback. Validate the exact authority, a single bearer header,
project path and fixed request framing. Reject unknown headers, browser
origins, ambiguous lengths, chunking and arbitrary host paths.

Accept one bounded module with a signed 32-bit argument per call.
Serialize guests, allow a four-connection backlog and limit request
reads to five seconds. The host runs in a new temporary directory with
minimal environment, stdin bytes, a 30-second timeout and no service
credential. Never pass HTTP headers, paths or environment to a guest.
Close each connection and drain the current call on shutdown. No retry
after uncertain delivery. See the [client contract](../compatibility/flash-apple.md).

## Limits and rollback

Use trusted developer modules only. There is no remote access, tenant
service, durable state, Linux isolation, broker capability or production
identity here. A missing entitlement or hardware refusal blocks startup.
Stop the listener and discard its throwaway token to revert to the CLI.
Keep `just dev-mac` independent. The physical test is `just test-mac-http`.
