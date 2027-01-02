#[cfg(feature = "dev-postgres")]
mod catalog;
#[cfg(all(target_os = "linux", feature = "dev-flash"))]
mod flash;
use crate::bootstrap::{App, log, now};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::Query,
    http::{HeaderMap, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use hyper::body::Incoming;
use orion_api_types::CreateSandbox;
use orion_application::{Mutation, ReadStore};
use orion_domain::*;
use orion_errors::{Code, PublicError, Result};
use orion_runtime_api::Backend;
use serde::Deserialize;
use serde_json::json;
use std::{convert::Infallible, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {
    limit: Option<usize>,
    page_token: Option<String>,
}

fn status(code: Code) -> StatusCode {
    use Code::*;
    match code {
        InvalidArgument => StatusCode::BAD_REQUEST,
        Unauthenticated => StatusCode::UNAUTHORIZED,
        Forbidden => StatusCode::FORBIDDEN,
        NotFound => StatusCode::NOT_FOUND,
        IdempotencyKeyReused | Conflict | StaleFence | Cancelled => StatusCode::CONFLICT,
        UnsupportedCapability | IncompatibleTemplate => StatusCode::UNPROCESSABLE_ENTITY,
        PreconditionFailed => StatusCode::PRECONDITION_FAILED,
        ResourceExhausted => StatusCode::TOO_MANY_REQUESTS,
        Unavailable | OutcomeUnknown => StatusCode::SERVICE_UNAVAILABLE,
        DeadlineExceeded => StatusCode::GATEWAY_TIMEOUT,
        Internal => StatusCode::INTERNAL_SERVER_ERROR,
        PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
    }
}
fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().ok_or(Code::InvalidArgument)?;
    if values.next().is_some() {
        return Err(Code::InvalidArgument);
    }
    value.to_str().map_err(|_| Code::InvalidArgument)
}
fn authorize(headers: &HeaderMap, token: &str) -> Result<()> {
    let auth = single(headers, "authorization").map_err(|_| Code::Unauthenticated)?;
    let key = auth.strip_prefix("Bearer ").ok_or(Code::Unauthenticated)?;
    if !bool::from(key.as_bytes().ct_eq(token.as_bytes())) {
        return Err(Code::Unauthenticated);
    }
    Ok(())
}
fn version(headers: &HeaderMap) -> Result<ResourceVersion> {
    let tag = single(headers, "if-match")?;
    let n = tag
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or(Code::InvalidArgument)?;
    let v = ResourceVersion::new(n.parse().map_err(|_| Code::InvalidArgument)?)?;
    if v.get().to_string() != n {
        return Err(Code::InvalidArgument);
    }
    Ok(v)
}
pub async fn handle<B: Backend + 'static>(
    app: Arc<App<B>>,
    req: Request<Incoming>,
) -> std::result::Result<Response, Infallible> {
    let id = single(req.headers(), "x-orion-request-id")
        .ok()
        .and_then(|s| s.parse::<RequestId>().ok())
        .unwrap_or_else(RequestId::generate);
    let mut response = match dispatch(&app, req).await {
        Ok(response) => response,
        Err(code) => {
            let mut out = (
                status(code),
                Json(json!({"error":PublicError::new(code,id.to_string())})),
            )
                .into_response();
            if code == Code::Unauthenticated {
                out.headers_mut()
                    .insert(header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
            }
            out
        }
    };
    response.headers_mut().insert(
        "x-orion-request-id",
        id.to_string().parse().expect("UUID is ASCII"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    log(id, "request", response.status().as_u16());
    Ok(response)
}
async fn dispatch<B: Backend>(app: &App<B>, req: Request<Incoming>) -> Result<Response> {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path();
    if parts.method == Method::GET && matches!(path, "/health/live" | "/health/ready") {
        #[cfg(feature = "dev-postgres")]
        if let Some(db) = &app.database {
            if path == "/health/ready" {
                db.call(app.config.principal.scope, |_| Ok(())).await?;
            }
            return Ok(Json(json!({"status":"ok","mode":"postgres-model"})).into_response());
        }
        if path == "/health/ready" && app.store.is_poisoned() {
            return Err(Code::Unavailable);
        }
        #[cfg(all(target_os = "linux", feature = "dev-flash"))]
        if let Some(pool) = &app.flash {
            if path == "/health/ready" && !pool.ready() {
                return Err(Code::Unavailable);
            }
            return Ok(
                Json(json!({"status":"ok","mode":"flash","spares":pool.capacity()}))
                    .into_response(),
            );
        }
        return Ok(Json(json!({"status":"ok","mode":"development"})).into_response());
    }
    authorize(&parts.headers, &app.config.token)?;
    let principal = app.config.principal;
    let scope = principal.scope;
    let segments: Vec<_> = path.split('/').collect();
    let ["", "v1", "projects", project, tail @ ..] = segments.as_slice() else {
        return Err(Code::NotFound);
    };
    if project.parse::<ProjectId>()? != scope.project {
        return Err(Code::Forbidden);
    }
    let is_list = parts.method == Method::GET && tail == ["sandboxes"];
    if parts.uri.query().is_some() && !is_list {
        return Err(Code::InvalidArgument);
    }
    let data = to_bytes(Body::new(body), 16384)
        .await
        .map_err(|_| Code::PayloadTooLarge)?;
    #[cfg(feature = "dev-postgres")]
    if matches!(tail, ["templates" | "images" | "images:build", ..]) {
        return catalog::route(app, &parts, tail, &data).await;
    }
    let create = parts.method == Method::POST && tail == ["sandboxes"];
    #[cfg(all(target_os = "linux", feature = "dev-flash"))]
    if let Some(pool) = &app.flash {
        let checkpoint = matches!(tail,["sandboxes",id] if id.ends_with(":hibernate")||id.ends_with(":resume"))
            && pool.permits(orion_node::flash::Grant::Checkpoint);
        if parts.method == Method::POST && !create && !checkpoint {
            return flash::route(pool, scope, tail, &parts.headers, &data).await;
        }
        if parts.method == Method::GET && matches!(tail, ["sandboxes", ..]) {
            let lost = pool.lost(scope);
            if !lost.is_empty() {
                let mut store = app.store.lock().map_err(|_| Code::Unavailable)?;
                for id in lost {
                    store.observe_loss(scope, id, now())?;
                }
            }
        }
    }
    if !create && !data.is_empty() {
        return Err(Code::InvalidArgument);
    }
    let store = || app.store.lock().map_err(|_| Code::Unavailable);
    if parts.method == Method::GET {
        return match tail {
            ["sandboxes"] => {
                let Query(q) = Query::<ListParams>::try_from_uri(&parts.uri)
                    .map_err(|_| Code::InvalidArgument)?;
                #[cfg(feature = "dev-postgres")]
                if let Some(db) = &app.database {
                    let page = db
                        .call(scope, move |r| {
                            r.list_model(
                                principal,
                                q.limit.unwrap_or(25),
                                q.page_token.as_deref(),
                                orion_store::model::digest(),
                            )
                        })
                        .await?;
                    return Ok(Json(page).into_response());
                }
                let page = store()?.list(
                    principal,
                    q.limit.unwrap_or(25),
                    q.page_token.as_deref(),
                    now(),
                )?;
                Ok(Json(page).into_response())
            }
            ["sandboxes", id] => {
                let id = id.parse()?;
                #[cfg(feature = "dev-postgres")]
                if let Some(db) = &app.database {
                    return Ok(resource(db.call(scope, move |r| r.model_get(id)).await?));
                }
                Ok(resource(store()?.get(scope, id)?.clone()))
            }
            ["operations", id] => {
                let id = id.parse()?;
                #[cfg(feature = "dev-postgres")]
                if let Some(db) = &app.database {
                    let op = db.call(scope, move |r| r.model_operation(id)).await?;
                    return Ok(Json(op).into_response());
                }
                Ok(Json(store()?.operation(scope, id)?.clone()).into_response())
            }
            _ => Err(Code::NotFound),
        };
    }
    let action = match (&parts.method, tail) {
        (&Method::POST, ["sandboxes"]) => {
            let mime =
                single(&parts.headers, "content-type").map_err(|_| Code::UnsupportedMediaType)?;
            if !mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
            {
                return Err(Code::UnsupportedMediaType);
            }
            let wire: CreateSandbox =
                serde_json::from_slice(&data).map_err(|_| Code::InvalidArgument)?;
            #[cfg(all(target_os = "linux", feature = "dev-flash"))]
            if app.flash.is_some()
                && (
                    wire.resource_limits.cpu_millis,
                    wire.resource_limits.memory_mib,
                ) != orion_runtime_api::FLASH_SLOT_LIMITS
            {
                return Err(Code::UnsupportedCapability);
            }
            Mutation::Create(wire.try_into()?)
        }
        (&Method::DELETE, ["sandboxes", id]) => Mutation::Change {
            target: id.parse()?,
            kind: Kind::Delete,
            version: version(&parts.headers)?,
        },
        (&Method::POST, ["sandboxes", action]) => {
            let (id, verb) = action.split_once(':').ok_or(Code::NotFound)?;
            let kind = match verb {
                "hibernate" => Kind::Hibernate,
                "resume" => Kind::Resume,
                _ => return Err(Code::NotFound),
            };
            Mutation::Change {
                target: id.parse()?,
                kind,
                version: version(&parts.headers)?,
            }
        }
        _ => return Err(Code::MethodNotAllowed),
    };
    let key = single(&parts.headers, "idempotency-key")?;
    #[cfg(feature = "dev-postgres")]
    if let Some(db) = &app.database {
        let key = key.to_owned();
        let op = db
            .call(scope, move |r| {
                r.submit_model(principal, &key, &action, now())
            })
            .await?;
        return Ok(accepted(scope, op));
    }
    let op = store()?.submit(principal, key, action, now())?;
    app.work.notify_one();
    Ok(accepted(scope, op))
}

fn accepted(scope: Scope, op: Operation) -> Response {
    let url = format!("/v1/projects/{}/operations/{}", scope.project, op.id);
    (StatusCode::ACCEPTED, [(header::LOCATION, url)], Json(op)).into_response()
}

fn resource(item: orion_application::Sandbox) -> Response {
    let etag = format!("\"{}\"", item.lifecycle.metadata.resource_version.get());
    ([(header::ETAG, etag)], Json(item)).into_response()
}
