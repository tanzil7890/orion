//! Fixed components and policy-bound calls. Scope and authentication were checked before routing.
use super::*;
use orion_node::flash::{Action, Grant, Pool};

fn json_request<'a, T: Deserialize<'a>>(headers: &HeaderMap, body: &'a [u8]) -> Result<T> {
    if !single(headers, "content-type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
    {
        return Err(Code::UnsupportedMediaType);
    }
    serde_json::from_slice(body).map_err(|_| Code::InvalidArgument)
}

pub async fn route(
    pool: &Pool,
    scope: Scope,
    tail: &[&str],
    headers: &HeaderMap,
    data: &[u8],
) -> Result<Response> {
    let (id, request, action, timeout) = match tail {
        ["sandboxes", id, "calls"] => {
            if !pool.brokered() {
                return Err(Code::UnsupportedCapability);
            }
            let b: orion_api_types::FlashCall = json_request(headers, data)?;
            let limit = b.max_bytes as usize;
            let action = if b.operation == "module" {
                Action::Module {
                    wasm: b.input,
                    arg: b.arg,
                    limit,
                }
            } else {
                if b.arg != 0 {
                    return Err(Code::InvalidArgument);
                }
                let grant = match b.operation.as_str() {
                    "read" => Grant::Read,
                    "write" => Grant::Write,
                    "fetch" => Grant::Fetch,
                    "tool" => Grant::Tool,
                    "secret" => Grant::Secret,
                    _ => return Err(Code::InvalidArgument),
                };
                Action::Capability {
                    grant,
                    input: b.input,
                    limit,
                }
            };
            (id.parse()?, b.exec_id.parse()?, action, b.timeout_ms.into())
        }
        ["sandboxes", id, "execs"] => {
            let body: orion_api_types::FlashExec = json_request(headers, data)?;
            let component = match body.function.as_str() {
                "echo" if !body.input.is_empty() => format!("echo:{}", body.input),
                "read" | "increment" | "fixture" | "fail" | "identity" | "trap" | "spin"
                | "flood"
                    if body.input.is_empty() =>
                {
                    body.function
                }
                _ => return Err(Code::InvalidArgument),
            };
            (
                id.parse()?,
                body.exec_id.parse()?,
                Action::Exec {
                    component,
                    limit: body.max_bytes as usize,
                },
                u64::from(body.timeout_ms),
            )
        }
        ["sandboxes", id, "execs", verb] => {
            let request = verb
                .strip_suffix(":cancel")
                .ok_or(Code::NotFound)?
                .parse()?;
            if !data.is_empty() {
                return Err(Code::InvalidArgument);
            }
            pool.cancel(scope, id.parse()?, request)?;
            return Ok(Json(json!({"exec_id":request,"cancel_requested":true})).into_response());
        }
        ["sandboxes", verb] => {
            let (id, verb) = verb.split_once(':').ok_or(Code::NotFound)?;
            match verb {
                "hibernate" | "resume" => return Err(Code::UnsupportedCapability),
                "rewind" => {
                    let body: orion_api_types::FlashRewind = json_request(headers, data)?;
                    (id.parse()?, body.exec_id.parse()?, Action::Rewind, 1000)
                }
                _ => return Err(Code::NotFound),
            }
        }
        _ => return Err(Code::MethodNotAllowed),
    };
    action.validate()?;
    let local = pool.clone();
    let output =
        tokio::task::spawn_blocking(move || local.dispatch(scope, id, request, action, timeout))
            .await
            .map_err(|_| Code::OutcomeUnknown)??;
    Ok(Json(
        json!({"exec_id":request,"stdout":output.stdout,"stderr":output.stderr,
        "exit_code":output.exit_code}),
    )
    .into_response())
}
