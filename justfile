default:
    @just --list

doctor:
    cargo run --locked -q -p xtask -- doctor

bootstrap: doctor
    cargo metadata --format-version 1 --no-deps --locked > /dev/null
    cargo run --locked -q -p orion-control -- --version

fmt:
    cargo fmt --all

lint:
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings

test:
    cargo test --locked --workspace --all-features

check:
    cargo run --locked -q -p xtask -- check

run-dev: dev-fake

security:
    cargo deny --locked check
    gitleaks git --redact --no-banner

release-check:
    cargo build --locked --release -p orion-control
    python3 tools/ci/manifest.py

production-check:
    cargo check --locked --release
    python3 tools/ci/release.py

generate:
    python3 tools/ci/notices.py write
    mkdir -p target
    python3 tools/ci/contracts.py write
    cd api && buf format -w && buf lint && buf build -o ../target/orion-v1.binpb

verify-generated:
    python3 tools/ci/notices.py
    mkdir -p target
    python3 tools/ci/contracts.py
    cd api && buf format --exit-code --diff && buf lint && buf build -o ../target/orion-v1.binpb

dev-fake:
    cargo run --locked -q -p orion-control --features dev-fake -- serve

# Signed metadata and local cache integration on Linux and macOS.
test-snapshot:
    cargo test --locked -p orion-artifacts -p orion-cas -p orion-crypto -p orion-snapshot -p snapshot-inspector

# Disposable PostgreSQL 16 cluster. No network or system database.
# Private, temporary lifecycle model. Stop the API and cluster with Ctrl+C.
dev-postgres:
    cargo build --locked -p orion-control --features dev-postgres --bin orion-control --example postgres-demo
    python3 tools/postgres.py serve

test-postgres:
    cargo test --locked -p orion-store -p orion-eventing -p orion-placement --lib --tests
    python3 tools/postgres.py

test-contract:
    cargo build --locked -q -p orion-control --features dev-fake
    python3 tests/contract/http_test.py

runner-smoke:
    cargo build --locked -p orion-node -p orion-runner --features dev-fake
    target/debug/orion-node dev-smoke

test-runner: runner-smoke
    python3 tests/integration/node-runner/runner_test.py

# Portable template policy, archive, cache and build evidence tests.
test-image:
    cargo test --locked -p orion-image -p orion-builder -p image-inspector --all-features
    cargo test --locked -p orion-node --features dev-template --lib
    python3 -I tests/integration/image-build/test_hermetic.py
    python3 -I tests/integration/image-build/test_reports.py

# In-process routing and preview client tests. Real VM checks use isolated Linux.
test-edge:
    cargo test --locked -p orion-edge -p orion-crypto -p orion-exec --all-features
    python3 tests/integration/edge-node/preview_test.py

# Offline token verification and hot dispatch overhead, excluding VM and transport.
benchmark-edge:
    cargo test --locked --release -p orion-edge --test dispatch -- --ignored --nocapture --test-threads=1

# Native Apple Silicon development. No service or administrator privileges.
setup-mac:
    python3 tools/mac.py setup
    PATH="$PWD/.orion/bin:$PATH" just bootstrap

doctor-mac:
    python3 tools/mac.py doctor

test-mac: doctor-mac
    PATH="$PWD/.orion/bin:$PATH" just check production-check
    just flash-mac
    python3 tests/conformance/runtime/flash/test_apple_vm.py
    just test-mac-http

# Authenticated loopback access to a new hardware-backed Flash VM per call.
flash-mac-serve:
    python3 -u tests/conformance/runtime/flash/apple.py serve

test-mac-http:
    python3 -u tests/conformance/runtime/flash/test_apple_http.py --live

# Modeled loopback API only. Hardware-backed guests use flash-mac.
dev-mac:
    #!/bin/bash
    set -euo pipefail
    echo 'Orion modeled API only. Use just flash-mac for hardware. Stop with Ctrl+C.'
    cargo build --locked -q -p orion-control --features dev-fake
    export ORION__ENVIRONMENT="${ORION__ENVIRONMENT-development}"
    export ORION__CONTROL__PROJECT_ID="${ORION__CONTROL__PROJECT_ID-prj_018f7465-04d4-7000-8000-000000000001}"
    if [[ -z "${ORION__CONTROL__TOKEN+x}" ]]; then
        token="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
        export ORION__CONTROL__TOKEN="$token"
        echo 'Private throwaway token generated. For a client, export a shared development token before starting.'
    fi
    exec target/debug/orion-control serve

flash-mac-build:
    python3 -u tests/conformance/runtime/flash/apple.py build

flash-mac:
    python3 -u tests/conformance/runtime/flash/apple.py verify

flash-mac-run module arg="0":
    python3 -u tests/conformance/runtime/flash/apple.py run -- {{quote(module)}} {{quote(arg)}}

benchmark-mac samples="300":
    python3 -u tests/conformance/runtime/flash/apple.py benchmark {{quote(samples)}}

# Artifact load and decryption only. No VM or external network.
benchmark-snapshot:
    cargo test --locked --release -p orion-snapshot snapshot_restore_benchmark -- --ignored --nocapture

# Opt-in network check against a fixed, public Orion compatibility fixture.
benchmark-snapshot-remote:
    cargo test --locked --release -p orion-snapshot encrypted::remote_fixture_benchmark -- --exact --ignored --nocapture

# Match the broker's development build for the local publication path.
benchmark-snapshot-commit:
    cargo test --locked -p orion-snapshot snapshot_publication_benchmark -- --ignored --nocapture
