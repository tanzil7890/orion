use super::*;
use uuid::Uuid;
#[derive(Clone, Copy)]
pub(super) struct Cursor {
    principal: Principal,
    limit: usize,
    offset: usize,
    end: usize,
    expires: u64,
}
#[derive(Serialize, Debug)]
pub struct Page {
    pub items: Vec<Sandbox>,
    pub next_page_token: Option<String>,
}
impl<B: Backend> Control<B> {
    /// Random opaque references bind the principal, insertion boundary,
    /// position, query and expiry. Inserts never shift a previous page.
    pub fn list(
        &mut self,
        principal: Principal,
        limit: usize,
        token: Option<&str>,
        now: u64,
    ) -> Result<Page> {
        if !(1..=100).contains(&limit) {
            return Err(Code::InvalidArgument);
        }
        self.cursors.retain(|_, v| v.expires > now);
        let c = if let Some(token) = token {
            let id = Uuid::parse_str(token).map_err(|_| Code::InvalidArgument)?;
            let c = *self.cursors.get(&id).ok_or(Code::InvalidArgument)?;
            if c.principal != principal || c.limit != limit || id.to_string() != token {
                return Err(Code::InvalidArgument);
            }
            c
        } else {
            Cursor {
                principal,
                limit,
                offset: 0,
                end: self.order.len(),
                expires: now.saturating_add(300_000),
            }
        };
        let mut items = Vec::with_capacity(limit);
        let mut next_page_token = None;
        for i in c.offset..c.end {
            let (scope, id) = self.order[i];
            if scope != principal.scope {
                continue;
            }
            if items.len() == limit {
                if self.cursors.len() >= 1024 {
                    return Err(Code::ResourceExhausted);
                }
                let token = Uuid::new_v4();
                self.cursors.insert(token, Cursor { offset: i, ..c });
                next_page_token = Some(token.to_string());
                break;
            }
            items.push(self.get(scope, id)?.clone());
        }
        Ok(Page {
            items,
            next_page_token,
        })
    }
}
