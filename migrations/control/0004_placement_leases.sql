-- One global capacity row per physical node. It contains no tenant data.
-- Row security on individual reservations must never hide competing usage.
CREATE TABLE orion.placement_nodes (
    id uuid PRIMARY KEY,
    region text NOT NULL CHECK (octet_length(region) BETWEEN 1 AND 128),
    descriptor jsonb NOT NULL CHECK (jsonb_typeof(descriptor) = 'object'
        AND octet_length(descriptor::text) <= 16384),
    valid_until timestamptz NOT NULL CHECK (isfinite(valid_until)),
    healthy boolean NOT NULL GENERATED ALWAYS AS ((descriptor->>'healthy')::boolean) STORED,
    draining boolean NOT NULL GENERATED ALWAYS AS ((descriptor->>'draining')::boolean) STORED,
    cpu_millis bigint NOT NULL CHECK (cpu_millis BETWEEN 1 AND 2147483647),
    memory_mib bigint NOT NULL CHECK (memory_mib BETWEEN 1 AND 2147483647),
    disk_mib bigint NOT NULL CHECK (disk_mib BETWEEN 1 AND 2147483647),
    slots bigint NOT NULL CHECK (slots BETWEEN 1 AND 2147483647),
    used_cpu bigint NOT NULL DEFAULT 0 CHECK (used_cpu BETWEEN 0 AND cpu_millis),
    used_memory bigint NOT NULL DEFAULT 0 CHECK (used_memory BETWEEN 0 AND memory_mib),
    used_disk bigint NOT NULL DEFAULT 0 CHECK (used_disk BETWEEN 0 AND disk_mib),
    used_slots bigint NOT NULL DEFAULT 0 CHECK (used_slots BETWEEN 0 AND slots)
);
CREATE INDEX region_inventory ON orion.placement_nodes (region, id);

-- Retain the managed generation after retirement. Old callbacks cannot fall
-- back to the unassigned repository path. Version 3 rows have no lease.
ALTER TABLE orion.sandboxes ADD COLUMN assignment_generation bigint
    CHECK (assignment_generation BETWEEN 1 AND generation);
ALTER TABLE orion.sandbox_operations
    ADD UNIQUE (tenant_id,project_id,sandbox_id,generation,id);

-- A single row represents both the capacity reservation and its writer
-- authority. Retired rows keep their original generation and fence.
CREATE TABLE orion.sandbox_leases (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    node_id uuid NOT NULL REFERENCES orion.placement_nodes(id),
    generation bigint NOT NULL CHECK (generation > 0),
    fencing_token bigint NOT NULL CHECK (fencing_token > 0),
    cpu_millis bigint NOT NULL CHECK (cpu_millis BETWEEN 1 AND 2147483647),
    memory_mib bigint NOT NULL CHECK (memory_mib BETWEEN 1 AND 2147483647),
    disk_mib bigint NOT NULL CHECK (disk_mib BETWEEN 1 AND 2147483647),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL CHECK (isfinite(expires_at)),
    released_at timestamptz,
    PRIMARY KEY (tenant_id,project_id,id),
    FOREIGN KEY (tenant_id,project_id,sandbox_id,generation,operation_id)
        REFERENCES orion.sandbox_operations(tenant_id,project_id,sandbox_id,generation,id),
    UNIQUE (tenant_id,project_id,sandbox_id,fencing_token),
    CHECK (expires_at > created_at),
    CHECK (released_at IS NULL OR released_at >= created_at)
);
CREATE UNIQUE INDEX single_writer ON orion.sandbox_leases (tenant_id,project_id,sandbox_id)
    WHERE released_at IS NULL;
CREATE INDEX project_placements ON orion.sandbox_leases (tenant_id,project_id,node_id)
    WHERE released_at IS NULL;
CREATE INDEX expiring_leases ON orion.sandbox_leases (tenant_id,project_id,expires_at,id)
    WHERE released_at IS NULL;
ALTER TABLE orion.sandbox_leases ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.sandbox_leases FORCE ROW LEVEL SECURITY;
CREATE POLICY lease_scope ON orion.sandbox_leases USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
