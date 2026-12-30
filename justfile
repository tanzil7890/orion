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

test-contract:
    cargo build --locked -q -p orion-control --features dev-fake
    python3 tests/contract/http_test.py

runner-smoke:
    cargo build --locked -p orion-node -p orion-runner --features dev-fake
    target/debug/orion-node dev-smoke

test-runner: runner-smoke
    python3 tests/integration/node-runner/runner_test.py

# Native Apple Silicon development. No service or administrator privileges.
flash-mac-build:
    python3 -u tests/conformance/runtime/flash/apple.py build

flash-mac:
    python3 -u tests/conformance/runtime/flash/apple.py verify

flash-mac-run module arg="0":
    python3 -u tests/conformance/runtime/flash/apple.py run -- {{quote(module)}} {{quote(arg)}}
