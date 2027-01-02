-- One signed build can become one immutable template. Many builds may
-- share an image. Keep the hash, sequence, and publication history even
-- after the revoked envelope is collected. Never repurpose a revision.
CREATE TABLE orion.template_revisions (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    revision text NOT NULL CHECK (revision ~ '^sha256:[0-9a-f]{64}$'),
    image_id text NOT NULL CHECK (image_id ~ '^sha256:[0-9a-f]{64}$'),
    snapshot text NOT NULL CHECK (snapshot ~ '^sha256:[0-9a-f]{64}$'),
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$' AND right(name,1) <> '-'),
    sequence integer NOT NULL CHECK (sequence > 0),
    envelope_hash bytea NOT NULL CHECK (octet_length(envelope_hash) = 32),
    envelope bytea,
    state text NOT NULL DEFAULT 'built' CHECK (state IN
        ('built','draft','testing','published','deprecated','revoked')),
    published_once boolean NOT NULL DEFAULT false,
    resource_version bigint NOT NULL DEFAULT 1 CHECK (resource_version > 0),
    CHECK (state = 'revoked' OR published_once = (state IN ('published','deprecated'))),
    CHECK (envelope IS NOT NULL OR state = 'revoked'),
    CHECK (octet_length(envelope) BETWEEN 1 AND 16384 AND sha256(envelope) = envelope_hash),
    PRIMARY KEY (tenant_id,project_id,revision),
    UNIQUE (tenant_id,project_id,name,sequence),
    FOREIGN KEY (tenant_id,project_id) REFERENCES orion.projects (tenant_id,id)
);
CREATE UNIQUE INDEX one_published_template ON orion.template_revisions
    (tenant_id,project_id,name) WHERE state='published';

CREATE TABLE orion.template_requests (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    key_digest bytea NOT NULL CHECK (octet_length(key_digest) = 32),
    request_hash bytea NOT NULL CHECK (octet_length(request_hash) = 32),
    revision text NOT NULL,
    PRIMARY KEY (tenant_id,project_id,key_digest),
    FOREIGN KEY (tenant_id,project_id,revision)
        REFERENCES orion.template_revisions (tenant_id,project_id,revision)
);

-- A pin protects retained bytes only. Authorization for a new activation
-- always requires a current Published record and fresh verification.
CREATE TABLE orion.template_pins (
    tenant_id uuid NOT NULL,
    project_id uuid NOT NULL,
    holder uuid NOT NULL,
    revision text NOT NULL,
    released boolean NOT NULL DEFAULT false,
    PRIMARY KEY (tenant_id,project_id,holder),
    FOREIGN KEY (tenant_id,project_id,revision)
        REFERENCES orion.template_revisions (tenant_id,project_id,revision)
);
CREATE INDEX active_template_pins ON orion.template_pins
    (tenant_id,project_id,revision) WHERE NOT released;

ALTER TABLE orion.template_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.template_revisions FORCE ROW LEVEL SECURITY;
CREATE POLICY template_scope ON orion.template_revisions USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.template_requests ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.template_requests FORCE ROW LEVEL SECURITY;
CREATE POLICY template_request_scope ON orion.template_requests USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
ALTER TABLE orion.template_pins ENABLE ROW LEVEL SECURITY;
ALTER TABLE orion.template_pins FORCE ROW LEVEL SECURITY;
CREATE POLICY template_pin_scope ON orion.template_pins USING (
    tenant_id = nullif(current_setting('orion.tenant_id', true), '')::uuid AND
    project_id = nullif(current_setting('orion.project_id', true), '')::uuid
);
