#!/usr/bin/env bash
# The qualification controller holds the database pin until this returns.
set -euo pipefail
test "$#" = 2
test "$RUNNER_ENVIRONMENT" = github-hosted
test "$(id -u)" != 0
scope=(org_018f7465-04d4-7000-8000-000000000002 prj_018f7465-04d4-7000-8000-000000000001)
node=target/debug/examples/admit-template
base=target/flash
mkdir -m 0700 "$base/template-cache"
bad="sha256:$(printf %064d 0)"
if "$node" "${scope[@]}" "$bad" "$2" >"$base/rejected" 2>"$base/refusal.log"; then exit 1; fi
test ! -s "$base/rejected"
grep -Fxq 'Error: PreconditionFailed' "$base/refusal.log"
# Verify cold fill and the cached read against the very same approval.
"$node" "${scope[@]}" "$1" "$2" | cmp - "$base/warm.snapshot"
"$node" "${scope[@]}" "$1" "$2" | bash tests/conformance/runtime/flash/run.sh --admitted
echo 'PASS node refused wrong revision and verified cold and cached artifacts under a catalog pin'
