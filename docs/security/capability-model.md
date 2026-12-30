# Flash v2 operator guide

Use this profile for single-project development on a disposable Linux KVM
host. It exposes an authenticated function API and a small set of brokered
operations. The original model and `flash.v1` remain available. Release
serving, arbitrary native binaries, shell commands, guest sockets, public
listeners and cross-host recovery are outside this profile.

## Reproduce the complete test

1. Run `just bootstrap` and `just check` in a clean checkout. The workspace
   needs a C toolchain and libcurl with TLS support. On Ubuntu install
   `pkg-config`, `libcurl4-openssl-dev`, `libssl-dev` and `ca-certificates`.
2. Run the focused checks below. They need Linux filesystem support.
   The protocol tests use a local socket pair. The node smoke test also
   needs permission to bind a named Unix socket.
3. For hardware, use **Actions → Orion isolated Linux qualification → Run
   workflow** on the trusted main branch. The job audits both pinned
   dependency graphs, builds offline, verifies the exact guest digest and
   checks KVM refusal and execution. It tests the original API before
   installing the brokered profile on that same disposable VM.
4. Inspect the authenticated API step for the Wasm result, cross-sandbox
   rejection, pinned HTTPS request, credential revocation, service
   replacement and sleeping deletion. The benchmark covers the original
   component path. The job discards all private state. No local KVM,
   privileged workstation access or cloud credentials are required for
   this route.
5. To return to the ordinary model, leave the runtime selector unset and
   run `just dev-fake`. Do not run the root provisioning harness on a shared
   development machine.

```sh
cargo test --locked -p orion-policy -p orion-protocol -p orion-fs-broker \
  -p orion-net-broker -p orion-secret-broker -p orion-exec -p orion-broker
cargo build --locked -p orion-control -p orion-broker --features dev-flash
just test-runner
```

## Deploy the development profile

The executable reference is [api.py](../../tests/conformance/runtime/flash/api.py).
Its install and brokered functions show the full order, ownership and
permissions. [The Flash guide](../compatibility/flash-function.md) describes
the isolated image build. The VM host requires cgroup v2, KVM, systemd and
enforcing AppArmor.

1. Provision separate identities for control (60970), the two workers
   (60971 and 60972) and the broker (60973). Use group 60970 for the protected
   sockets. Only the workers receive KVM access. Install the AppArmor profile,
   the control unit, the worker template and the broker unit from
   [deploy/systemd](../../deploy/systemd). Apply the brokered drop-in only
   to v2 workers. Its tmpfs is private, non-executable and limited to 64 MiB.
2. Create a trusted configuration directory at `/run/orion-flash-config`.
   Generate two independent 32-byte random files. Set `issuer` to mode 0400
   owned by the control identity and `vault` to mode 0400 owned by the
   broker. The control bearer token belongs in a root-only environment file.
   The worker root includes none of these files. Never put credentials
   into a repository, command-line argument or job output.
3. Write `policy` using the schema below. Set `revision` independently to
   the decimal version approved by the operator. Run the debug
   `orion-broker compile` as the trusted provisioner. It emits `public` and
   `bundle`. Protect those files, the policy and the revision from service
   writes. Each policy change needs a new revision, regenerated bundle and
   a deployment restart after draining old leases. Outstanding checkpoints
   require their original policy, key, host boot and compatible guest build.
4. Set `ORION__ENVIRONMENT=development`, the existing loopback address,
   token and project variables, and `ORION__CONTROL__RUNTIME=flash-brokered`.
   Start the broker and control service before starting the workers. Wait
   for `/health/ready` and a spare. The project ID must match the policy.
   Requests use the authenticated [local API](../development/local-api.md).
5. Delete resources before shutdown. The broker owns private directories
   under `/var/lib/orion-broker`. A failed or interrupted lease can leave
   state for explicit cleanup. The test VM and its keys are disposable.

A minimal policy for modules, private files and same-host checkpoints follows.
Omit grants to deny them. Host, address and tool fields remain present even
when their grants are absent.

```json
{
  "version": 1,
  "revision": 1,
  "project": "prj_018f7465-04d4-7000-8000-000000000001",
  "grants": ["module", "read", "write", "checkpoint"],
  "host": "",
  "addresses": [],
  "port": 443,
  "tool_digest": ""
}
```

The qualification adds `fetch`, `tool` and `secret`. It provisions public
address records for a single test domain and hashes the exact UTF-8 bytes
of the immutable [tool schema](../../crates/orion-policy/src/model.rs).
The broker rechecks each signed command, including the exact input,
tenant, expiry, image identity, sequence and current lease. Requiring a
capability at sandbox creation checks availability. Only the signed project
policy can grant it.

## Create and execute

POST the following to `/v1/projects/{project_id}/sandboxes` with a fresh
idempotency key. Poll the operation URL until it succeeds. Use its
`resource_id` in the sandbox path.

```json
{
  "profile": "flash",
  "image_or_template_ref": "flash.v2",
  "resource_limits": {"cpu_millis": 1000, "memory_mib": 384},
  "required_capabilities": ["script", "filesystem", "durable_checkpoint"]
}
```

POST to `/v1/projects/{project_id}/sandboxes/{sandbox_id}/calls`.
Use a fresh `req_` UUIDv7 each time and a JSON content type. This sample
exports `run(arg, counter)` and adds its two signed 32-bit inputs. It
returns `41` on a fresh sandbox. Call the existing `increment` function
through `/execs` once and the next invocation returns `42`.

```json
{
  "exec_id": "req_018f7465-04d4-7000-8000-000000000007",
  "operation": "module",
  "input": "0061736d0100000001070160027f7f017f030201000707010372756e00000a09010700200020016a0b",
  "arg": 41,
  "max_bytes": 256,
  "timeout_ms": 1000
}
```

The guest validates customer-supplied WebAssembly and interprets it in a
fresh store. The ABI accepts one exported `run(i32, i32) -> i32`. Each
module has at most 2 KiB of bytecode, 50,000 fuel, 32 calls of recursion,
16 KiB of value stack, one 64 KiB memory and one 64-element table. There
are no imports or WASI. A rejected module returns exit code 1. Use the
existing cancellation route for an active request. A worker failure or
wall-clock interruption can retire the sandbox.

## Broker calls

Use the same envelope. Leave `arg` at zero. Send the input as a string,
including for structured JSON. The trusted caller sequences calls explicitly.
The Wasm module has no direct file or networking imports.

| Operation | Input string | Result and enforcement |
| --- | --- | --- |
| `write` | `{"path":"note","data":"hello"}` | Atomic replacement in the sandbox workspace, empty stdout |
| `read` | `note` | UTF-8 file contents, bounded by the caller's output limit |
| `fetch` | `https://example.com/` | HTTPS GET with certificate and hostname verification, signed public IP pins and manual redirect checks |
| `tool` | JSON object with `digest` and `text` | Registered UTF-8 byte count as JSON, at most 1,024 input bytes of text |
| `secret` | `{"reference":"dev/sign","message":"hello"}` | Development HMAC in hex. The key stays inside the broker |
| `secret` | `revoke` | Revoke this lineage's development signer, including after resume |

Each call has a 10–3,000 ms deadline. Input and output are each capped
at 2,048 UTF-8 bytes for broker calls and the output cap for a module is
256 bytes. Bounded wire frames can reject highly escaped data earlier.
One request may run per lease. Two worker slots limit concurrent requests.
The broker caps retained directories at 32. Each lease lasts 30 seconds
and admits up to 4,096 calls. Request IDs are single-use within that lease.

The private file mount holds up to 32 files and 16 KiB in total. Names are
one ASCII component of at most 96 bytes. A leading dot, separators and
links are forbidden. Reads use descriptor-relative resolution. When the
service filter returns ENOSYS for `openat2`, a single validated component
is opened with `O_NOFOLLOW` and verified against the root mount ID. Other
errors fail closed. Writes sync a new private file before rename and sync
the directory afterward. Counters track operations and bytes.

The signed address list acts as a static resolver. Provision up to eight
addresses and one lowercase DNS name on port 443. Every answer must pass
the address checks. The broker uses a direct numeric connection with the
original TLS hostname, disables proxies, checks every redirect and allows
at most three connections per call. It bounds response headers, applies
a 64 KiB/s receive limit and counts body bytes across redirects. Only
restricted ASCII paths and queries are accepted. Logs include sandbox and
request IDs and counts. URLs, tool payloads and credentials are excluded.

## Hibernate, resume and delete

1. Read the current ETag. POST an empty request to the sandbox path
   suffixed with `:hibernate`. Supply If-Match and a fresh Idempotency-Key.
   Wait for the operation and the `hibernated` phase. The active runner
   exits. Only successful publication counts as a checkpoint. The broker
   seals the VM image and a sorted copy of the locked workspace, signs the
   manifest, then publishes the complete directory atomically.
2. With a spare available, obtain a new ETag and POST `:resume` with a
   different idempotency key. Wait for `ready`. A fresh runner restores
   actual VM state and receives new identity material. The workspace stays
   on the same host. Its exact bytes and revocation status must match the
   checkpoint. The previous Wasm store has already been discarded.
3. DELETE with a fresh ETag and key from either state. An uncertain
   operation requires inspection before any further action. Resume uses a
   single-use image and can lose it if a worker dies during delivery.
   Keep the control service alive through the round trip. The development
   profile has no control restart, host migration or remote backup support.

See [the trust decision](../adr/0011-host-capability-brokers.md) and
[the checkpoint decision](../adr/0016-one-use-encrypted-checkpoints.md)
for failure behavior. Test coverage lives in
[the capability suite](../../tests/conformance/capabilities),
[security tests](../../tests/security) and
[the isolated API qualification](../../tests/conformance/runtime/flash/api.py).
