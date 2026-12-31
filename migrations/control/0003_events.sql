-- Authorize the complete scope of every reference, including deferred
-- reservations. There is no historical queue backfill on upgrade.
ALTER TABLE orion.sandbox_operations ADD UNIQUE (tenant_id, project_id, id);

CREATE TABLE orion.idempotency_keys (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    actor bytea NOT NULL CHECK (octet_length(actor) = 8),
    kind smallint NOT NULL CHECK (kind BETWEEN 1 AND 4),
    target uuid,
    key_digest bytea NOT NULL CHECK (octet_length(key_digest) = 32),
    request_hash bytea NOT NULL CHECK (octet_length(request_hash) = 32),
    operation_id uuid NOT NULL,
    CHECK ((kind = 1) = (target IS NULL)),
    UNIQUE NULLS NOT DISTINCT (tenant_id, project_id, actor, kind, target, key_digest),
    PRIMARY KEY (tenant_id, project_id, operation_id),
    FOREIGN KEY (tenant_id, project_id, target)
        REFERENCES orion.sandboxes(tenant_id, project_id, id)
        DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (tenant_id, project_id, operation_id)
        REFERENCES orion.sandbox_operations(tenant_id, project_id, id)
        DEFERRABLE INITIALLY DEFERRED
);

CREATE TABLE orion.operation_events (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    sequence bigint NOT NULL CHECK (sequence > 0),
    reason text NOT NULL CHECK (reason IN
        ('imported','pending','dispatch','cancel','uncertain','success','failure','replay')),
    state smallint NOT NULL CHECK (state BETWEEN 1 AND 5),
    error_code text CHECK (octet_length(error_code) BETWEEN 1 AND 64),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (tenant_id, project_id, operation_id, sequence),
    FOREIGN KEY (tenant_id, project_id, operation_id)
        REFERENCES orion.sandbox_operations(tenant_id, project_id, id),
    CHECK (CASE WHEN state = 4 THEN error_code IS NOT NULL AND error_code <> 'outcome_unknown'
                WHEN state = 2 THEN error_code IS NULL OR error_code = 'outcome_unknown'
                ELSE error_code IS NULL END)
);

-- Immutable references to journal versions. Only the claim and acknowledgment
-- columns are mutable. Topic 1 indexes audit history, 2 wakes reconciliation.
CREATE TABLE orion.outbox (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    id uuid NOT NULL,
    operation_id uuid NOT NULL,
    version bigint NOT NULL,
    topic smallint NOT NULL CHECK (topic IN (1,2)),
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    token uuid,
    lease_until timestamptz,
    delivered_at timestamptz,
    PRIMARY KEY (tenant_id, project_id, id),
    UNIQUE (tenant_id, project_id, topic, operation_id, version),
    UNIQUE (tenant_id, project_id, topic, operation_id, version, id),
    FOREIGN KEY (tenant_id, project_id, operation_id, version)
        REFERENCES orion.operation_events(tenant_id, project_id, operation_id, sequence),
    CHECK ((token IS NULL) = (lease_until IS NULL)),
    CHECK (delivered_at IS NULL OR token IS NULL)
);
CREATE INDEX outstanding_events ON orion.outbox (tenant_id, project_id, queued_at, id)
    WHERE delivered_at IS NULL;

-- This row IS the local consumer effect. The exact source reference prevents
-- substituting a different topic or operation under an existing event ID.
CREATE TABLE orion.inbox (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    event_id uuid NOT NULL,
    topic smallint NOT NULL,
    operation_id uuid NOT NULL,
    version bigint NOT NULL,
    superseded boolean NOT NULL,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (tenant_id, project_id, event_id),
    UNIQUE (tenant_id, project_id, topic, operation_id, version),
    FOREIGN KEY (tenant_id, project_id, topic, operation_id, version, event_id)
        REFERENCES orion.outbox(tenant_id, project_id, topic, operation_id, version, id),
    CHECK (NOT superseded OR topic = 2)
);

ALTER TABLE orion.idempotency_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.idempotency_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY idempotency_keys_scope ON orion.idempotency_keys USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.operation_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.operation_events FORCE ROW LEVEL SECURITY;
CREATE POLICY operation_events_scope ON orion.operation_events USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY outbox_scope ON orion.outbox USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.inbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.inbox FORCE ROW LEVEL SECURITY;
CREATE POLICY inbox_scope ON orion.inbox USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
