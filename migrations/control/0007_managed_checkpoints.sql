-- Existing leases carry no storage authority. Keep the scoped lease row
-- as the evidence for a handoff even after its compute charge is returned.
ALTER TABLE orion.sandbox_leases
    ADD COLUMN stored boolean NOT NULL DEFAULT false,
    ADD COLUMN retained_disk boolean NOT NULL DEFAULT false,
    ADD COLUMN checkpoint bytea,
    ADD CHECK (NOT retained_disk OR (stored AND released_at IS NOT NULL)),
    ADD CHECK (checkpoint IS NULL OR (stored AND released_at IS NOT NULL
        AND octet_length(checkpoint) = 32 AND checkpoint <> decode(repeat('00',32),'hex')));

CREATE UNIQUE INDEX retained_writer_disk ON orion.sandbox_leases (tenant_id,project_id,sandbox_id)
    WHERE retained_disk;
CREATE INDEX reconcile_resumes ON orion.sandbox_operations (tenant_id,project_id,id)
    WHERE kind=3 AND state IN (1,2,3);
