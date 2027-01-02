//! Authenticated metadata operations only. No registry fetch, layer
//! parsing, publisher credentials, VM admission or build command here.
use super::*;
use orion_store::catalog::{Change, Digest, Record, State};
use std::collections::BTreeMap;

use orion_api_types::TemplateDraft;

fn response(record: Record) -> Response {
    let etag = format!("\"{}\"", record.resource_version.get());
    ([(header::ETAG, etag)], Json(record)).into_response()
}

fn mutation(tail: &[&str], headers: &HeaderMap, data: &[u8]) -> Result<Change> {
    if !data.is_empty()
        && !single(headers, "content-type")
            .map_err(|_| Code::UnsupportedMediaType)?
            .eq_ignore_ascii_case("application/json")
    {
        return Err(Code::UnsupportedMediaType);
    }
    match tail {
        ["images:build"] => Ok(Change::Build(data.to_vec())),
        ["templates"] => {
            let input: TemplateDraft =
                serde_json::from_slice(data).map_err(|_| Code::InvalidArgument)?;
            Ok(Change::Draft(input.revision.parse()?))
        }
        ["templates", path] => {
            if !data.is_empty() {
                return Err(Code::InvalidArgument);
            }
            // A digest itself contains one colon.
            let (id, verb) = path.rsplit_once(':').ok_or(Code::NotFound)?;
            let state = match verb {
                "test" => State::Testing,
                "publish" => State::Published,
                "deprecate" => State::Deprecated,
                "revoke" => State::Revoked,
                _ => return Err(Code::NotFound),
            };
            Ok(Change::Transition(id.parse()?, version(headers)?, state))
        }
        _ => Err(Code::NotFound),
    }
}

pub(super) async fn route<B: Backend>(
    app: &App<B>,
    parts: &axum::http::request::Parts,
    tail: &[&str],
    data: &[u8],
) -> Result<Response> {
    let db = app.database.as_ref().ok_or(Code::NotFound)?;
    let key = app.config.catalog.ok_or(Code::NotFound)?;
    let principal = app.config.principal;
    let scope = principal.scope;
    if parts.method == Method::POST {
        let token = single(&parts.headers, "idempotency-key")?.to_owned();
        let action = mutation(tail, &parts.headers, data)?;
        let item = db
            .call(scope, move |r| {
                r.submit_catalog(principal, &token, action, |bytes| key.verify(scope, bytes))
            })
            .await?;
        return Ok(response(item));
    }
    if parts.method != Method::GET {
        return Err(Code::MethodNotAllowed);
    }
    if !data.is_empty() {
        return Err(Code::InvalidArgument);
    }
    match tail {
        ["templates", id] => {
            let revision = id.parse()?;
            let record = db.call(scope, move |r| r.catalog_record(revision)).await?;
            if record.state == State::Built {
                return Err(Code::NotFound);
            }
            Ok(response(record))
        }
        ["templates"] => {
            let mut items = db.call(scope, |r| r.catalog()).await?;
            items.retain(|r| r.state != State::Built);
            Ok(Json(json!({"items":items})).into_response())
        }
        ["images"] | ["images", _] => {
            let filter = tail.get(1).map(|v| v.parse::<Digest>()).transpose()?;
            let mut images = BTreeMap::new();
            for item in db.call(scope, |r| r.catalog()).await? {
                images
                    .entry(item.metadata.image_id)
                    .or_insert_with(Vec::new)
                    .push(item);
            }
            let image = |(image_id, revisions): (Digest, Vec<Record>)| json!({"image_id":image_id,"revisions":revisions});
            if let Some(id) = filter {
                let revisions = images.remove(&id).ok_or(Code::NotFound)?;
                return Ok(Json(image((id, revisions))).into_response());
            }
            Ok(
                Json(json!({"items":images.into_iter().map(image).collect::<Vec<_>>()}))
                    .into_response(),
            )
        }
        _ => Err(Code::NotFound),
    }
}
