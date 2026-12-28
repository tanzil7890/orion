# 0006 · Generate HTTP inputs from the lifecycle contract

Use OpenAPI 3.1 with JSON syntax, the in-tree v1 generator and pinned rustfmt.
The development schema includes hibernate and resume for the modeled lifecycle.
Build internal descriptors with Buf 1.50.0. No internal RPC client is published.
Check drift on every build. Compare against the base revision until the first
release, with explicit reporting when the initial base has no API. Keep existing
routes, auth and schemas fixed. Add new routes separately. Roll back the schema,
generated wire types, translation and fixtures together.
