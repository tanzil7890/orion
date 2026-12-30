-- Validate effective privileges, including inherited grants. A session with
-- arbitrary SQL access is still trusted and must never be offered to a tenant.
SELECT NOT r.rolsuper AND NOT r.rolbypassrls AND NOT r.rolcreaterole
    AND NOT has_schema_privilege(current_user, 'orion', 'CREATE')
    AND row_security_active('orion.sandboxes')
    AND row_security_active('orion.sandbox_operations')
    AND row_security_active('orion.idempotency_keys')
    AND row_security_active('orion.operation_events')
    AND row_security_active('orion.outbox')
    AND row_security_active('orion.inbox')
    AND NOT EXISTS (
        SELECT FROM pg_class c
        WHERE c.relnamespace = 'orion'::regnamespace AND c.relkind = 'r'
          AND (
            pg_has_role(c.relowner, 'MEMBER')
            OR has_table_privilege(c.oid, 'DELETE,TRUNCATE,TRIGGER,REFERENCES')
            OR (c.relname IN ('organizations','projects') AND has_any_column_privilege(c.oid, 'SELECT'))
            OR (c.relname NOT IN ('sandboxes','sandbox_operations','idempotency_keys',
                                  'operation_events','outbox','inbox')
                AND has_any_column_privilege(c.oid, 'INSERT,UPDATE'))
            OR EXISTS (
                SELECT FROM pg_attribute a
                WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                  AND has_column_privilege(c.oid, a.attnum, 'INSERT')
                  AND (
                    (c.relname = 'outbox' AND a.attname NOT IN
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
                    OR (c.relname = 'sandbox_operations' AND a.attname IN
                        ('state','error_code','updated_at'))
                    OR (c.relname = 'outbox' AND a.attname IN
                        ('token','lease_until','delivered_at'))
                  )
            )
          )
    )
FROM pg_roles r WHERE r.rolname = current_user
