#!/bin/sh
# Run only in the clean compile unit. No build, control or signer credentials.
set -eu
umask 077
test "$$" = 1
test ! -e /dev/kvm
test ! -e /home/runner
test ! -w /guest
test ! -w /registry
test -w /work
mkdir /work/cargo
cp -R /registry /work/cargo/registry
read -r CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS </flags
export CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS
cd /guest
cargo build --frozen --release --target-dir=/work/target --target=x86_64-unknown-none -j 2 -q >&2
# The cross-compiled guest is always treated as data.
exec cat /work/target/x86_64-unknown-none/release/orion-flash-guest
