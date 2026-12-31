-- Version 4 inventory stays manual. A node key is pinned by the operator
-- at enrollment. A single outstanding challenge bounds replay state.
ALTER TABLE orion.placement_nodes
    ADD COLUMN node_key bytea UNIQUE CHECK (octet_length(node_key) = 32),
    ADD COLUMN cordoned boolean NOT NULL DEFAULT false,
    ADD COLUMN heartbeat_challenge uuid,
    ADD COLUMN heartbeat_until timestamptz CHECK (isfinite(heartbeat_until)),
    ADD COLUMN last_heartbeat timestamptz CHECK (isfinite(last_heartbeat)),
    ADD COLUMN lost_at timestamptz CHECK (isfinite(lost_at)),
    ADD CHECK ((heartbeat_challenge IS NULL) = (heartbeat_until IS NULL)),
    ADD CHECK (node_key IS NOT NULL OR (NOT cordoned AND heartbeat_challenge IS NULL
        AND last_heartbeat IS NULL AND lost_at IS NULL)),
    ADD CHECK (node_key IS NULL OR valid_until = 'epoch' OR (last_heartbeat IS NOT NULL
        AND valid_until <= last_heartbeat + interval '15 seconds')),
    ADD CHECK (NOT cordoned OR draining),
    ADD CHECK (lost_at IS NULL OR (last_heartbeat IS NOT NULL
        AND heartbeat_challenge IS NULL AND valid_until = 'epoch'));

-- Each new attempt replaces the one outstanding command digest. An old
-- lease gains no callback authority during expansion.
ALTER TABLE orion.sandbox_leases
    ADD COLUMN renewal_due boolean NOT NULL DEFAULT false,
    ADD COLUMN pending_challenge bytea CHECK (octet_length(pending_challenge) = 32),
    ADD COLUMN pending_until timestamptz CHECK (isfinite(pending_until)),
    ADD CHECK ((pending_challenge IS NULL) = (pending_until IS NULL));

-- Bounded per-project keyset scans after loss of the control process.
CREATE INDEX reconcile_creates ON orion.sandbox_operations (tenant_id,project_id,id)
    WHERE kind=1 AND state IN (1,2,3);
