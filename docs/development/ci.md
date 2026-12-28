# Verification

Run `just check` with Python 3.11+ and Rust installed. Run `just security`
with cargo-deny 0.22.3 and gitleaks 8.24.3. This second gate needs access to
the advisory database. Only unpublished workspace packages are private for
the license scan. There is no Orion license decision yet. CI runs both gates
with read-only permissions. The product naming policy uses one digest per
reserved lowercase word. Preserve legal notices and dependency metadata.

From a clean checkout `just release-check` builds a version-only release
binary and writes target/development.json. Treat checksums as development
evidence only. The qualification target is x86_64-unknown-linux-gnu.
Require the checks and owner review in repository settings before a release.

CI also runs `just test-runner` on an unprivileged Linux runner and
`just production-check` to guard debug-only dependencies. The first API
introduction has no previous schema on main. Later comparisons use the base
commit. A deliberate deletion and a stale generated fixture must be rejected.
The handbook progress checker compares the work list and handoff sections
across the two filenames.
