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
