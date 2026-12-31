//! Opaque, scoped references to a bounded set of database-side cursors.
use crate::{Repository, database, models, repository::SANDBOX};
use orion_application::{Page, Principal, Sandbox};
use orion_errors::{Code, Result};
use uuid::Uuid;

impl Repository<'_> {
    /// Return an insertion-ordered page. A cursor retains the first page's
    /// insertion boundary and five-minute expiry across service restarts.
    pub fn list(
        &mut self,
        principal: Principal,
        limit: usize,
        token: Option<&str>,
    ) -> Result<Page> {
        self.page(principal, limit, token, None)
    }

    /// The development model must never enumerate managed or live resources.
    #[cfg(feature = "dev-model")]
    pub fn list_model(
        &mut self,
        principal: Principal,
        limit: usize,
        token: Option<&str>,
        digest: [u8; 32],
    ) -> Result<Page> {
        if digest != crate::model::digest() {
            return Err(Code::Forbidden);
        }
        self.page(principal, limit, token, Some(digest.as_slice()))
    }

    fn page(
        &mut self,
        principal: Principal,
        limit: usize,
        token: Option<&str>,
        digest: Option<&[u8]>,
    ) -> Result<Page> {
        if self.tenant != models::uuid(principal.scope.org)?
            || self.project != models::uuid(principal.scope.project)?
        {
            return Err(Code::Forbidden);
        }
        if !(1..=100).contains(&limit) {
            return Err(Code::InvalidArgument);
        }
        let cursor = match token {
            Some(s) => Some(
                Uuid::parse_str(s)
                    .ok()
                    .filter(|id| id.to_string() == s)
                    .ok_or(Code::InvalidArgument)?,
            ),
            None => None,
        };
        self.change(|repo| {
            let rows = repo
                .tx
                .query(
                    &format!(include_str!("pages.sql"), sandbox = SANDBOX),
                    &[
                        &repo.tenant,
                        &repo.project,
                        &cursor,
                        &&principal.identity.to_be_bytes()[..],
                        &(limit as i32),
                        &digest,
                    ],
                )
                .map_err(database)?;
            let first = rows.first().ok_or(Code::InvalidArgument)?;
            let next: Option<Uuid> = first.try_get("next_token").map_err(database)?;
            if next.is_none() && first.try_get("has_more").map_err(database)? {
                return Err(Code::ResourceExhausted);
            }
            let mut items = Vec::with_capacity(limit);
            for row in &rows {
                if row
                    .try_get::<_, Option<i64>>("list_position")
                    .map_err(database)?
                    .is_some()
                {
                    let current = models::sandbox(row)?;
                    #[cfg(feature = "dev-model")]
                    if digest.is_some() {
                        crate::model::check(&current)?;
                    }
                    items.push(Sandbox {
                        spec: current.spec,
                        lifecycle: current.lifecycle,
                    });
                }
            }
            Ok(Page {
                items,
                next_page_token: next.map(|id| id.to_string()),
            })
        })
    }
}
