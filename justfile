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
    cargo clippy --locked --workspace --all-targets -- -D warnings

test:
    cargo test --locked --workspace

check:
    cargo run --locked -q -p xtask -- check

run-dev:
    cargo run --locked -q -p orion-control -- --version

security:
    cargo deny --locked check
    gitleaks git --redact --no-banner

release-check:
    cargo build --locked --release -p orion-control
    python3 tools/ci/manifest.py

production-check:
    cargo check --locked -p orion-control --release
    python3 tools/ci/release.py
