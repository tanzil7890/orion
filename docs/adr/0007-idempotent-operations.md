# 0007 · Idempotent mutations

Hash validated fields with sorted labels and capabilities under a versioned
domain separator. Bind a key to actor, organization, project, route, method
and target. A replay after authorization returns the current state of the
original operation. Different input conflicts. Retain associations and
tombstones for the full process lifetime. When full, refuse new work and
reserve room for deletes. A restart discards all data including retry history.
Never carry the development retry contract across process restarts.
