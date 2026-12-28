# Lifecycle

Create starts pending, progresses through placing and starting, and becomes
ready only after activation. Hibernate and resume each require the matching
prior phase. Delete can supersede every live intent. The controller records
deleting and then deleted. A tombstone remains visible in development.
Resource versions cover observed changes too. Refresh them after polling.
Timestamps are Unix milliseconds. A cancelled operation has no dispatched
effect. An uncertain running operation requires inspection before resolution.
