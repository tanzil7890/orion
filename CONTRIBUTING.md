# Contributing to Orion

Start with the [handbook](ORION_BRANDED_IMPLEMENTATION_PLAN.md) and [status](docs/development/implementation-status.md).
Create a topic branch from main. Use a short imperative commit title with a scope.
Keep changes independently reviewable and describe rollback, compatibility,
resource bounds and affected invariants. Request code owner review before merge.

Run local formatting, lint, unit and contract checks. Run fault and isolation
tests for changed boundaries on the appropriate trusted host. Report omitted
checks. Submit performance changes with a reproducible command, host details,
workload, cache conditions, percentiles, raw sample counts and failures.
Change schemas before generated artifacts and regenerate in the same commit.

For a new dependency document purpose, maintenance, license, checksum and
security review. Commit the lockfile. For architectural changes add a numbered
decision to docs/adr with context, decision, consequences and rollback.
Supersede accepted records with links. See [security reporting](SECURITY.md).
