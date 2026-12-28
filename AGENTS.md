# Orion engineering

Read ORION_BRANDED_IMPLEMENTATION_PLAN.md, the active work package in section 37,
docs/development/implementation-status.md, relevant decisions, code and tests.
Work in reviewable commits in order. Identify the paths, preserved behavior and
tests before editing. Keep both plan trackers in sync.

Keep generated files reproducible. Update the input and regenerate. Do not weaken
authentication, tenant scoping, fencing, resource limits, or isolation. Disable
unqualified capabilities. Never run a guest on the host. A missing hardware
or security check leaves its gate open.

Document contract or trust changes in an ADR. Run the documented checks, record
actual evidence, failures and the next work package. Preserve unrelated files,
history and user changes. Never force-push or run destructive migrations.
