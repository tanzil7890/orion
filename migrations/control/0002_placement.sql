-- Expand only. Existing rows remain unassigned and prior writers still work.
ALTER TABLE orion.sandboxes
    ADD COLUMN name text CHECK (octet_length(name) BETWEEN 1 AND 128),
    ADD COLUMN assigned_region text CHECK (octet_length(assigned_region) BETWEEN 1 AND 128),
    ADD COLUMN assigned_node_id uuid,
    ADD COLUMN runtime_backend smallint CHECK (runtime_backend > 0);
CREATE UNIQUE INDEX live_sandbox_name ON orion.sandboxes (tenant_id, project_id, name)
    WHERE name IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX assigned_sandboxes ON orion.sandboxes (tenant_id, project_id, assigned_node_id, id)
    WHERE assigned_node_id IS NOT NULL AND deleted_at IS NULL;
