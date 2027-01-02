# Orion Flash function runtime

The Linux service uses an x86-64 KVM guest and an authenticated loopback API. The
`flash.v1` contract runs built-in functions, retains state and supports
rewind. The [Flash v2 operator guide](../security/capability-model.md)
covers customer WebAssembly, broker calls and persistent guest state.
The default development server still uses the original lifecycle model.

For local function development on an M3 or other ARM64 Mac, use the
[Apple Silicon guide](flash-apple.md). It covers the native developer
host, image checks, authenticated development HTTP and physical VM tests.

## Reproduce the qualification

1. Run `just check`, `just production-check` and `cargo test --locked -p orion-protocol`.
   Read [ADR 0009](../adr/0009-flash-version-pinning.md) and
   [ADR 0010](../adr/0010-flash-qualification.md). The native SDK remains
   outside the default control and node build graphs.
2. Check [the release pin](../../third_party/upstreams.lock) and
   [digests](../../third_party/checksums/flash.sha256). The approved upstream
   release is 0.20.0 under Apache-2.0. The build consumes original Cargo
   archives, preserves attribution and verifies the repository identity,
   license, revision, both dependency graphs and the final guest ELF.
3. For the native build install the isolated toolchain with
   `rustup toolchain install 1.95.0 --profile minimal --target x86_64-unknown-none`.
   Run `python3 tests/conformance/runtime/flash/build.py` on Linux x86-64.
   An offline builder can supply `--cache` with the Cargo archive directory
   after populating the full dependency cache. Inspect manifests, locks
   and logs under `target/flash`. Never run the guest ELF on the host.
4. The [hardware workflow](../../.github/workflows/orion-isolation.yml)
   runs on a fresh hosted Ubuntu 26.04 VM. Once merged, use **Actions →
   Orion isolated Linux qualification → Run workflow** on `main`.
   Its read-only GitHub CLI step
   resolves the public repository ID. Separate audit steps verify the
   temporary guest and host graphs before frozen release compilation.
   A missing device must produce refusal. The positive KVM probe runs the
   shared backend suites, adversarial fixtures, clone and rewind tests.
5. CI builds `cargo build --locked -p orion-control -p orion-broker --features dev-flash`.
   The [HTTP test](../../tests/conformance/runtime/flash/api.py) provisions
   fixed service accounts and the AppArmor policy only on a disposable host.
   The control unit selects `ORION__ENVIRONMENT=development` and
   `ORION__CONTROL__RUNTIME=flash`. A random token stays in a root-only
   file outside the worker root. The test starts and stops the services,
   kills one runner, checks cleanup and then switches to `flash-brokered`
   for the v2 round trip. It removes its temporary credentials on exit.
   Never run this provisioning script against a shared machine.
6. Review the [performance record](../benchmarks/flash-baseline.md) and
   the subsequent development smoke test. To roll back, discard the CI VM,
   unset the runtime selector and use `just dev-fake`. No migration is needed.

## Exercise the original flash.v1 API

Use the existing project-scoped bearer token and JSON content type.
The base collection is `/v1/projects/{project_id}/sandboxes`. Check
`GET /health/ready` for Flash mode and available spares. Create with POST
and a unique `Idempotency-Key` of 16–128 URL-safe characters.

```json
{
  "profile": "flash",
  "image_or_template_ref": "flash.v1",
  "resource_limits": {"cpu_millis": 1000, "memory_mib": 384},
  "required_capabilities": ["script", "template_rewind", "template_clone"]
}
```

Poll the returned operation URL until success, then use its `resource_id`.
A second create clones the pristine template in a separate runner. It never
copies tenant state. With both slots occupied a new activation fails for
capacity. Use a fresh canonical `req_` UUIDv7 for each command in a lease.

| Method and suffix after the collection | Action |
| --- | --- |
| `GET /{id}` | Inspect status and ETag. A lost runner becomes failed. |
| `POST /{id}/execs` | Execute one allowlisted function. |
| `POST /{id}/execs/{exec_id}:cancel` | Send no body. Acknowledges the cancellation request. Read the original call for its outcome. |
| `POST /{id}:rewind` | Send an object containing only a new `exec_id`. Restore the empty template and reseed. |
| `DELETE /{id}` | Supply current `If-Match` and a new `Idempotency-Key`. Poll the resulting operation. |

Example execution body for `POST /{id}/execs`

```json
{
  "exec_id": "req_018f7465-04d4-7000-8000-000000000123",
  "function": "echo",
  "input": "hello Orion",
  "timeout_ms": 1000,
  "max_bytes": 128
}
```

The response includes the same ID, `stdout`, `stderr` and `exit_code`.
Echo takes 1–128 UTF-8 bytes. All other functions take an empty string.
Increment twice, read 2, rewind, then read 0. The identity fixture returns
two fresh 64-bit samples for isolation testing. Neither is an access token.

| Function | Result |
| --- | --- |
| `echo`, `read`, `increment`, `identity` | Return the input, current counter, incremented value or test identity. |
| `fixture`, `fail` | Exercise multiline output and a nonzero guest exit with stderr. |
| `trap`, `spin`, `flood` | Test guest fault, interruptible loop and oversized result. |

Execution accepts 10–3,000 ms and a combined 1–256 byte output budget.
The worker only calls the embedded component. The versioned input is a
one-byte version, opcode, length and payload. The return includes a version,
exit code, two byte counts and the corresponding bytes. The host validates
the bounded fixture result after SDK decoding. This is a unary interface.
The v1 route rejects customer modules and durable recovery.

Malformed inputs return 400, duplicate command IDs or simultaneous calls
409, incompatible requests 422, and output overflow 429. A trap returns
500, a lost worker 503 and an interrupted deadline 504. An accepted cancel
normally ends the original call with 409 and `cancelled`. A completion
race can produce `outcome_unknown`. Inspect the sandbox and delete it.
Never replay an uncertain mutation automatically. Commands require a
live 30-second lease. The [OpenAPI contract](../../api/openapi/orion-control-v1.yaml)
is the source for the generated request types.
