//! Administrative pins outlive the transaction and survive client loss.
//! Recovery must reconcile a lost holder before releasing its pin.
use super::{Digest, Metadata, Repository, Scope, State, database, uuid};
use orion_domain::RequestId;
use orion_errors::{Code, Result};

impl Repository<'_> {
    /// Admit the exact published revision under the operator's current key.
    /// Return its authenticated bytes only after the transaction commits.
    /// A retained pin protects storage, never a new dispatch after revocation.
    pub fn pin_template(
        &mut self,
        id: Digest,
        holder: RequestId,
        verify: impl Fn(&[u8]) -> Result<(Scope, Metadata)>,
    ) -> Result<Vec<u8>> {
        self.change(|r| {
            r.lock_catalog()?;
            let item = r.catalog_record(id)?;
            if item.state != State::Published {
                return Err(Code::Forbidden);
            }
            let bytes = r.verified_envelope(&item.metadata, verify)?;
            let holder = uuid(holder)?;
            let revision = id.to_string();
            if let Some(row) =
                r.tx.query_opt(
                    "SELECT revision,released FROM orion.template_pins
                WHERE tenant_id=$1 AND project_id=$2 AND holder=$3",
                    &[&r.tenant, &r.project, &holder],
                )
                .map_err(database)?
            {
                if row.try_get::<_, &str>(0).map_err(database)? != revision
                    || row.try_get::<_, bool>(1).map_err(database)?
                {
                    return Err(Code::Conflict);
                }
                return Ok(bytes);
            }
            let count: i64 =
                r.tx.query_one(
                    "SELECT count(*) FROM orion.template_pins
                WHERE tenant_id=$1 AND project_id=$2",
                    &[&r.tenant, &r.project],
                )
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if count >= 4096 {
                return Err(Code::ResourceExhausted);
            }
            r.tx.execute(
                "INSERT INTO orion.template_pins(tenant_id,project_id,revision,holder)
                VALUES ($1,$2,$3,$4)",
                &[&r.tenant, &r.project, &revision, &holder],
            )
            .map_err(database)?;
            Ok(bytes)
        })
    }

    pub fn release_template(&mut self, id: Digest, holder: RequestId) -> Result<()> {
        self.change(|r| {
            r.lock_catalog()?;
            let n =
                r.tx.execute(
                    "UPDATE orion.template_pins SET released=true
                WHERE tenant_id=$1 AND project_id=$2 AND revision=$3 AND holder=$4",
                    &[&r.tenant, &r.project, &id.to_string(), &uuid(holder)?],
                )
                .map_err(database)?;
            if n != 1 {
                return Err(Code::NotFound);
            }
            Ok(())
        })
    }

    /// Collect only unpinned revoked envelopes. Keep audit metadata, the
    /// publication high water mark, pin tombstones and retry receipts.
    pub fn collect_templates(&mut self) -> Result<u64> {
        self.change(|r| {
            r.lock_catalog()?;
            r.tx.execute(
                "UPDATE orion.template_revisions t SET envelope=NULL,
                resource_version=resource_version+1
                WHERE t.tenant_id=$1 AND t.project_id=$2 AND t.state='revoked'
                  AND t.envelope IS NOT NULL AND NOT EXISTS (
                    SELECT FROM orion.template_pins p WHERE p.tenant_id=$1 AND p.project_id=$2
                    AND p.revision=t.revision AND NOT p.released)",
                &[&r.tenant, &r.project],
            )
            .map_err(database)
        })
    }
}
