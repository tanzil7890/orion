-- The sequence determines order, not visibility. A writer can commit a
-- smaller position after page one. Retain the top-level inserting
-- transaction across updates so later pages can exclude that writer.
ALTER TABLE orion.sandboxes
    ADD COLUMN list_position bigint GENERATED ALWAYS AS IDENTITY,
    ADD COLUMN inserted_xid xid8 NOT NULL DEFAULT pg_current_xact_id();
CREATE UNIQUE INDEX sandbox_position ON orion.sandboxes (tenant_id, project_id, list_position);

-- Reuse expired slots without granting deletion rights. Store only snapshot
-- metadata, never an open transaction, guest data or an unbounded ID list.
CREATE TABLE orion.sandbox_pages (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    slot smallint NOT NULL CHECK (slot BETWEEN 1 AND 1024),
    token uuid NOT NULL DEFAULT gen_random_uuid(),
    actor bytea NOT NULL CHECK (octet_length(actor) = 8),
    page_size integer NOT NULL CHECK (page_size BETWEEN 1 AND 100),
    model_digest bytea CHECK (octet_length(model_digest) = 32),
    last_position bigint NOT NULL CHECK (last_position > 0),
    end_position bigint NOT NULL CHECK (end_position > last_position),
    initial_snapshot pg_snapshot NOT NULL CHECK (pg_column_size(initial_snapshot) <= 16384),
    own_xid xid8,
    expires_at timestamptz NOT NULL CHECK (isfinite(expires_at)),
    PRIMARY KEY (tenant_id, project_id, slot),
    UNIQUE (tenant_id, project_id, token),
    FOREIGN KEY (tenant_id, project_id) REFERENCES orion.projects(tenant_id, id)
);
ALTER TABLE orion.sandbox_pages ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.sandbox_pages FORCE ROW LEVEL SECURITY;
CREATE POLICY page_scope ON orion.sandbox_pages USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
