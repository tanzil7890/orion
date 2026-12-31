-- Store the insert visibility of the first page. A later page reads current
-- lifecycle values, even if an UPDATE replaced the original tuple. The
-- high-water mark also excludes later writes in the reader's own transaction.
WITH boundary AS MATERIALIZED (
    SELECT 0::bigint AS last_position, max(list_position) AS end_position,
           pg_current_snapshot() AS initial_snapshot, pg_current_xact_id_if_assigned() AS own_xid,
           clock_timestamp() + interval '5 minutes' AS expires_at
    FROM orion.sandboxes WHERE tenant_id=$1 AND project_id=$2
    HAVING $3::uuid IS NULL
    UNION ALL
    SELECT last_position,end_position,initial_snapshot,own_xid,expires_at
    FROM orion.sandbox_pages
    WHERE tenant_id=$1 AND project_id=$2 AND token=$3 AND actor=$4 AND page_size=$5
      AND model_digest IS NOT DISTINCT FROM $6::bytea AND expires_at>clock_timestamp()
), candidates AS MATERIALIZED (
    {sandbox}
      AND list_position > (SELECT last_position FROM boundary)
      AND list_position <= (SELECT end_position FROM boundary)
      AND (inserted_xid = (SELECT own_xid FROM boundary)
           OR pg_visible_in_snapshot(inserted_xid, (SELECT initial_snapshot FROM boundary)))
      AND ($6 IS NULL OR (template_digest=$6 AND runtime_profile=1
           AND spec->>'image_or_template_ref'='dev.v1' AND assigned_node_id IS NULL
           AND assignment_generation IS NULL AND fencing_token=1))
    ORDER BY list_position LIMIT ($5::integer + 1)
), shown AS MATERIALIZED (
    SELECT * FROM candidates ORDER BY list_position LIMIT $5
), available AS (
    -- Spread competing requests across slots. A race can never replace a live
    -- cursor. The upsert checks expiry again under the conflicting row lock.
    SELECT slot FROM generate_series(1,1024) AS slots(slot)
    WHERE (SELECT count(*) FROM candidates) > $5 AND NOT EXISTS (
        SELECT FROM orion.sandbox_pages p
        WHERE p.tenant_id=$1 AND p.project_id=$2 AND p.slot=slots.slot
          AND p.expires_at>statement_timestamp()
    )
    ORDER BY random() LIMIT 1
), issued AS (
    INSERT INTO orion.sandbox_pages AS p
        (tenant_id,project_id,slot,actor,page_size,model_digest,last_position,
         end_position,initial_snapshot,own_xid,expires_at)
    SELECT $1,$2,slot,$4,$5,$6,(SELECT max(list_position) FROM shown),
           end_position,initial_snapshot,own_xid,expires_at
    FROM boundary CROSS JOIN available
    WHERE expires_at>clock_timestamp() AND pg_column_size(initial_snapshot)<=16384
    ON CONFLICT (tenant_id,project_id,slot) DO UPDATE SET
        token=DEFAULT,actor=excluded.actor,page_size=excluded.page_size,
        model_digest=excluded.model_digest,last_position=excluded.last_position,
        end_position=excluded.end_position,initial_snapshot=excluded.initial_snapshot,
        own_xid=excluded.own_xid,expires_at=excluded.expires_at
    WHERE p.expires_at<=clock_timestamp()
    RETURNING token
)
-- No boundary signals a bad token. An empty first page has one NULL item.
SELECT shown.*, (SELECT token FROM issued) AS next_token,
       (SELECT count(*) FROM candidates) > $5 AS has_more
FROM boundary LEFT JOIN shown ON true ORDER BY shown.list_position
