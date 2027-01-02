-- Validate effective privileges, including inherited grants. A session with
-- arbitrary SQL access is still trusted and must never be offered to a tenant.
SELECT NOT r.rolsuper AND NOT r.rolbypassrls AND NOT r.rolcreaterole
    AND NOT has_schema_privilege(current_user, 'orion', 'CREATE')
    AND row_security_active('orion.sandboxes')
    AND row_security_active('orion.sandbox_pages')
    AND ($3::boolean OR (has_table_privilege('orion.sandbox_pages','SELECT')
    AND has_column_privilege('orion.sandbox_pages','slot','INSERT')
    AND has_column_privilege('orion.sandbox_pages','token','UPDATE')))
    AND row_security_active('orion.sandbox_operations')
    AND row_security_active('orion.idempotency_keys')
    AND row_security_active('orion.operation_events')
    AND row_security_active('orion.outbox')
    AND row_security_active('orion.inbox')
    AND row_security_active('orion.sandbox_leases')
    -- The optional catalog roles are disjoint. A control HTTP login
    -- cannot release pin records or overwrite a stored envelope.
    AND row_security_active('orion.template_revisions')
    AND row_security_active('orion.template_requests')
    AND row_security_active('orion.template_pins')
    AND has_any_column_privilege('orion.template_revisions','SELECT') = ($2::boolean OR $3::boolean)
    AND has_any_column_privilege('orion.template_requests','SELECT') = $2
    AND has_any_column_privilege('orion.template_pins','SELECT') = $3
    AND (NOT $2 OR (
        has_column_privilege('orion.template_revisions','revision','INSERT')
        AND has_column_privilege('orion.template_revisions','state','UPDATE')
        AND has_column_privilege('orion.template_requests','key_digest','INSERT')
    ))
    AND (NOT $3 OR (
        has_column_privilege('orion.template_revisions','envelope','UPDATE')
        AND has_column_privilege('orion.template_pins','holder','INSERT')
        AND has_column_privilege('orion.template_pins','released','UPDATE')
    ))
    -- Only the dedicated scheduler has inventory and lease privileges.
    AND has_any_column_privilege('orion.placement_nodes','SELECT') = $1::boolean
    AND has_any_column_privilege('orion.sandbox_leases','SELECT') = $1
    AND (NOT $1 OR (
        has_column_privilege('orion.sandboxes','fencing_token','UPDATE')
        AND has_column_privilege('orion.sandbox_operations','fencing_token','UPDATE')
        AND has_column_privilege('orion.placement_nodes','used_slots','UPDATE')
        AND has_column_privilege('orion.sandbox_leases','id','INSERT')
        AND has_column_privilege('orion.sandbox_leases','pending_challenge','UPDATE')
        AND has_column_privilege('orion.sandbox_leases','pending_until','UPDATE')
        AND has_column_privilege('orion.sandbox_leases','renewal_due','UPDATE')
        AND has_column_privilege('orion.sandbox_leases','stored','INSERT')
        AND has_column_privilege('orion.sandbox_leases','retained_disk','UPDATE')
        AND has_column_privilege('orion.sandbox_leases','checkpoint','UPDATE')
    ))
    AND NOT EXISTS (
        SELECT FROM pg_class c
        WHERE c.relnamespace = 'orion'::regnamespace AND c.relkind = 'r'
          AND (
            pg_has_role(c.relowner, 'MEMBER')
            OR has_table_privilege(c.oid, 'DELETE,TRUNCATE,TRIGGER,REFERENCES')
            OR (c.relname IN ('organizations','projects') AND has_any_column_privilege(c.oid, 'SELECT'))
            OR ($3 AND c.relname NOT IN ('schema_migrations','template_revisions','template_pins')
                AND has_any_column_privilege(c.oid,'SELECT,INSERT,UPDATE'))
            OR (c.relname NOT IN ('sandboxes','sandbox_operations','idempotency_keys',
                                  'operation_events','outbox','inbox','sandbox_pages')
                AND NOT ($2 AND c.relname IN ('template_revisions','template_requests'))
                AND NOT ($3 AND c.relname IN ('template_revisions','template_pins'))
                AND NOT ($1 AND c.relname IN ('placement_nodes','sandbox_leases'))
                AND has_any_column_privilege(c.oid, 'INSERT,UPDATE'))
            OR EXISTS (
                SELECT FROM pg_attribute a
                WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                  AND has_column_privilege(c.oid, a.attnum, 'INSERT')
                  AND (
                    c.relname = 'placement_nodes'
                    OR (c.relname = 'template_revisions' AND (NOT $2 OR a.attname NOT IN
                        ('tenant_id','project_id','revision','image_id','snapshot','name','sequence','envelope','envelope_hash')))
                    OR (c.relname = 'template_pins' AND a.attname='released')
                    OR (c.relname = 'sandboxes' AND a.attname IN
                        ('assigned_node_id','assigned_region','assignment_generation','runtime_backend',
                         'list_position','inserted_xid'))
                    OR (c.relname = 'sandbox_pages' AND a.attname = 'token')
                    OR (c.relname = 'sandbox_leases' AND a.attname NOT IN
                        ('tenant_id','project_id','id','sandbox_id','operation_id','node_id',
                         'generation','fencing_token','cpu_millis','memory_mib','disk_mib','expires_at','stored'))
                    OR (c.relname = 'outbox' AND a.attname NOT IN
                        ('tenant_id','project_id','id','operation_id','version','topic'))
                    OR (c.relname = 'operation_events' AND a.attname = 'recorded_at')
                    OR (c.relname = 'inbox' AND a.attname = 'received_at')
                  )
            )
            OR EXISTS (
                SELECT FROM pg_attribute a
                WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                  AND has_column_privilege(c.oid, a.attnum, 'UPDATE')
                  AND NOT (
                    (c.relname = 'sandboxes' AND a.attname IN
                        ('status','desired_state','phase','generation','observed_generation',
                         'resource_version','updated_at','deleted_at'))
                    OR ($2 AND c.relname='template_revisions' AND a.attname IN
                        ('state','published_once','resource_version'))
                    OR ($3 AND c.relname='template_revisions' AND a.attname IN
                        ('envelope','resource_version'))
                    OR ($3 AND c.relname='template_pins' AND a.attname='released')
                    OR (c.relname = 'sandbox_pages' AND a.attname IN
                        ('token','actor','page_size','model_digest','last_position',
                         'end_position','initial_snapshot','own_xid','expires_at'))
                    OR (c.relname = 'sandbox_operations' AND a.attname IN
                        ('state','error_code','updated_at'))
                    OR ($1 AND (
                        (c.relname = 'sandboxes' AND a.attname IN
                            ('assigned_region','assigned_node_id','runtime_backend',
                             'assignment_generation','fencing_token'))
                        OR (c.relname = 'sandbox_operations' AND a.attname = 'fencing_token')
                        OR (c.relname = 'placement_nodes' AND a.attname IN
                            ('used_cpu','used_memory','used_disk','used_slots'))
                        OR (c.relname = 'sandbox_leases' AND a.attname IN ('expires_at','released_at','pending_challenge','pending_until','renewal_due','retained_disk','checkpoint'))
                    ))
                    OR (c.relname = 'outbox' AND a.attname IN
                        ('token','lease_until','delivered_at'))
                  )
            )
          )
    )
FROM pg_roles r WHERE r.rolname = current_user
