-- Control metadata only. The migration role owns this schema, not the service.
CREATE TABLE orion.organizations (
    id uuid PRIMARY KEY
);
CREATE TABLE orion.projects (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES orion.organizations(id),
    UNIQUE (tenant_id, id)
);

CREATE TABLE orion.sandboxes (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    spec jsonb NOT NULL CHECK (jsonb_typeof(spec) = 'object' AND octet_length(spec::text) <= 16384),
    status jsonb NOT NULL CHECK (jsonb_typeof(status) = 'object' AND octet_length(status::text) <= 16384),
    desired_state smallint NOT NULL CHECK (desired_state BETWEEN 1 AND 4),
    phase smallint NOT NULL CHECK (phase BETWEEN 1 AND 13),
    generation bigint NOT NULL CHECK (generation > 0),
    observed_generation bigint NOT NULL CHECK (observed_generation BETWEEN 0 AND generation),
    resource_version bigint NOT NULL CHECK (resource_version >= generation),
    fencing_token bigint NOT NULL CHECK (fencing_token > 0),
    runtime_profile smallint NOT NULL CHECK (runtime_profile BETWEEN 1 AND 4),
    template_digest bytea NOT NULL CHECK (octet_length(template_digest) = 32),
    created_at timestamptz(3) NOT NULL,
    updated_at timestamptz(3) NOT NULL,
    deleted_at timestamptz(3),
    CHECK (created_at >= 'epoch' AND updated_at >= created_at AND isfinite(updated_at)),
    CHECK ((observed_generation = 0) = (phase = 1)),
    CHECK ((deleted_at IS NOT NULL) = (phase = 13)),
    CHECK (deleted_at IS NULL OR deleted_at = updated_at),
    CHECK (phase NOT IN (12, 13) OR desired_state = 4),
    FOREIGN KEY (tenant_id, project_id) REFERENCES orion.projects(tenant_id, id),
    UNIQUE (tenant_id, project_id, id)
);
CREATE INDEX sandbox_order ON orion.sandboxes (tenant_id, project_id, created_at, id);

CREATE TABLE orion.sandbox_operations (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    fencing_token bigint NOT NULL CHECK (fencing_token > 0),
    kind smallint NOT NULL CHECK (kind BETWEEN 1 AND 4),
    state smallint NOT NULL CHECK (state BETWEEN 1 AND 5),
    error_code text CHECK (octet_length(error_code) BETWEEN 1 AND 64),
    created_at timestamptz(3) NOT NULL,
    updated_at timestamptz(3) NOT NULL,
    CHECK (created_at >= 'epoch' AND updated_at >= created_at AND isfinite(updated_at)),
    CHECK (CASE WHEN state = 4 THEN error_code IS NOT NULL AND error_code <> 'outcome_unknown'
                WHEN state = 2 THEN error_code IS NULL OR error_code = 'outcome_unknown'
                ELSE error_code IS NULL END),
    FOREIGN KEY (tenant_id, project_id, sandbox_id) REFERENCES orion.sandboxes(tenant_id, project_id, id),
    UNIQUE (tenant_id, project_id, sandbox_id, generation)
);
CREATE INDEX operation_order ON orion.sandbox_operations (tenant_id, project_id, created_at, id);

-- NULL scope means zero visible rows. Transaction-local settings reset to
-- an empty string after commit or rollback on a reused connection.
ALTER TABLE orion.sandboxes ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.sandboxes FORCE ROW LEVEL SECURITY;
CREATE POLICY sandbox_scope ON orion.sandboxes USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.sandbox_operations ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.sandbox_operations FORCE ROW LEVEL SECURITY;
CREATE POLICY operation_scope ON orion.sandbox_operations USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
