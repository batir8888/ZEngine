//! JSON-RPC 2.0 messages of the control server.
//!
//! - Request: `{"jsonrpc": "2.0", "id": 1, "method": "scene.tree", "params": {...}}` (params: an object or absent).
//! - Success: `result` = `{"data": ..., "warnings": [...], "human": "..."}`, the `zengine` envelope's parts.
//! - Failure: `error` = `{"code", "message", "data": {"token", "exitCode", "data"?, "human"?, "diagnostics"?}}`. The
//!   standard codes are used for malformed requests (-32700, -32600), unknown methods (-32601) and bad parameters
//!   (-32602); every other error is `-32000 - exitCode`. Clients branch on `data.token` (`NOT_FOUND`, ...).

use serde_json::{Map, json};
use zengine_core::Json;

use crate::error::{CliError, CliResult, Diag, Kind};
use crate::report::Report;

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// Application errors: `SERVER_ERROR - exitCode`.
pub const SERVER_ERROR: i64 = -32000;

/// The JSON-RPC error code of an error kind.
pub fn error_code(kind: Kind) -> i64 {
    match kind {
        Kind::Usage => INVALID_PARAMS,
        k => SERVER_ERROR - k.exit_code() as i64,
    }
}

/// `result` of a successful call (moves data without cloning).
pub fn result_json_owned(r: Report) -> Json {
    let mut m = Map::new();
    m.insert("data".into(), r.data);
    m.insert("warnings".into(), json!(r.warnings));
    if let Some(h) = r.human {
        m.insert("human".into(), Json::String(h));
    }
    Json::Object(m)
}

/// `result` of a successful call.
pub fn result_json(r: &Report) -> Json {
    let mut m = Map::new();
    m.insert("data".into(), r.data.clone());
    m.insert("warnings".into(), json!(r.warnings));
    if let Some(h) = &r.human {
        m.insert("human".into(), json!(h));
    }
    Json::Object(m)
}

/// `error` of a failed call (moves error fields without cloning).
pub fn error_json_owned(e: CliError, code: i64) -> Json {
    let mut data = Map::new();
    data.insert("token".into(), json!(e.kind.token()));
    data.insert("exitCode".into(), json!(e.kind.exit_code()));
    if let Some(d) = e.data {
        data.insert("data".into(), *d);
    }
    if let Some(h) = e.human {
        data.insert("human".into(), Json::String(h));
    }
    if !e.diagnostics.is_empty() {
        data.insert("diagnostics".into(), Json::Array(e.diagnostics.iter().map(Diag::to_json).collect()));
    }
    json!({"code": code, "message": e.message, "data": data})
}

/// `error` of a failed call.
pub fn error_json(e: &CliError, code: i64) -> Json {
    let mut data = Map::new();
    data.insert("token".into(), json!(e.kind.token()));
    data.insert("exitCode".into(), json!(e.kind.exit_code()));
    if let Some(d) = &e.data {
        data.insert("data".into(), (**d).clone());
    }
    if let Some(h) = &e.human {
        data.insert("human".into(), json!(h));
    }
    if !e.diagnostics.is_empty() {
        data.insert("diagnostics".into(), Json::Array(e.diagnostics.iter().map(Diag::to_json).collect()));
    }
    json!({"code": code, "message": e.message, "data": data})
}

/// A full response object, consuming `id` and `outcome` without cloning their JSON payloads.
pub fn response_owned(id: Json, outcome: CliResult<Report>) -> Json {
    let mut m = Map::with_capacity(3);
    m.insert("jsonrpc".into(), Json::String("2.0".into()));
    m.insert("id".into(), id);
    match outcome {
        Ok(r) => {
            m.insert("result".into(), result_json_owned(r));
        }
        Err(e) => {
            let code = if e.kind == Kind::NotFound && e.message.starts_with("Unknown method") {
                METHOD_NOT_FOUND
            } else {
                error_code(e.kind)
            };
            m.insert("error".into(), error_json_owned(e, code));
        }
    }
    Json::Object(m)
}

/// A full response object.
pub fn response(id: &Json, outcome: &CliResult<Report>) -> Json {
    match outcome {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": result_json(r)}),
        Err(e) => {
            let code = if e.kind == Kind::NotFound && e.message.starts_with("Unknown method") {
                METHOD_NOT_FOUND
            } else {
                error_code(e.kind)
            };
            json!({"jsonrpc": "2.0", "id": id, "error": error_json(e, code)})
        }
    }
}

/// An error response for a request that could not be read (`id` null).
pub fn failure(id: &Json, code: i64, kind: Kind, message: &str) -> Json {
    json!({"jsonrpc": "2.0", "id": id, "error": error_json(&CliError::new(kind, message), code)})
}

/// A parsed request.
#[derive(Clone, Debug)]
pub struct Request {
    /// `None` for a notification (no response is sent).
    pub id: Option<Json>,
    pub method: String,
    pub params: Json,
}

/// Reads an owned request object without cloning `id` or `params`; `Err` is the error response to send.
pub fn parse_request_owned(j: Json) -> Result<Request, Json> {
    let Json::Object(mut o) = j else {
        return Err(failure(&Json::Null, INVALID_REQUEST, Kind::Usage, "A request is a JSON object"));
    };
    let id = o.remove("id");
    let bad = |id: &Option<Json>, m: &str| failure(id.as_ref().unwrap_or(&Json::Null), INVALID_REQUEST, Kind::Usage, m);
    if o.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
        return Err(bad(&id, "\"jsonrpc\" must be \"2.0\""));
    }
    let Some(Json::String(method)) = o.remove("method") else {
        return Err(bad(&id, "No \"method\""));
    };
    let params = match o.remove("params") {
        None | Some(Json::Null) => Json::Object(Map::new()),
        Some(p @ Json::Object(_)) => p,
        Some(_) => {
            return Err(failure(
                id.as_ref().unwrap_or(&Json::Null),
                INVALID_PARAMS,
                Kind::Usage,
                "\"params\" must be an object (by-name parameters)",
            ));
        }
    };
    Ok(Request { id, method, params })
}

/// Reads a request object; `Err` is the error response to send.
pub fn parse_request(j: &Json) -> Result<Request, Json> {
    parse_request_owned(j.clone())
}

/// The outcome of a response object, consuming `resp` without cloning its payload.
pub fn parse_response_owned(resp: Json) -> CliResult<Report> {
    let Json::Object(mut obj) = resp else {
        return Err(CliError::new(Kind::Internal, format!("Not a JSON-RPC response: {resp}")));
    };
    if let Some(Json::Object(mut r)) = obj.remove("result") {
        let data = r.remove("data").unwrap_or(Json::Null);
        let warnings = match r.remove("warnings") {
            Some(Json::Array(a)) => a
                .into_iter()
                .filter_map(|w| match w {
                    Json::String(s) => Some(s),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut rep = Report::new(data).warnings(warnings);
        rep.human = match r.remove("human") {
            Some(Json::String(s)) => Some(s),
            _ => None,
        };
        return Ok(rep);
    }
    let Some(Json::Object(mut e)) = obj.remove("error") else {
        return Err(CliError::new(Kind::Internal, format!("Not a JSON-RPC response: {}", Json::Object(obj))));
    };
    let message = match e.remove("message") {
        Some(Json::String(s)) => s,
        _ => String::new(),
    };
    let code = e.get("code").and_then(Json::as_i64);
    let mut d = match e.remove("data") {
        Some(Json::Object(m)) => m,
        _ => Map::new(),
    };
    let kind = match d.get("token").and_then(Json::as_str) {
        Some(t) => Kind::from_token(t),
        None => match code {
            Some(METHOD_NOT_FOUND) => Kind::NotFound,
            Some(INVALID_PARAMS | INVALID_REQUEST | PARSE_ERROR) => Kind::Usage,
            _ => Kind::Internal,
        },
    };
    let mut err = CliError::new(kind, message);
    if let Some(x) = d.remove("data") {
        err = err.with_data(x);
    }
    if let Some(Json::String(h)) = d.remove("human") {
        err = err.with_human(h);
    }
    if let Some(Json::Array(ds)) = d.remove("diagnostics") {
        err = err.with_diagnostics(ds.iter().map(Diag::from_json).collect());
    }
    Err(err)
}

/// The outcome of a response object, as the CLI reports it.
pub fn parse_response(resp: &Json) -> CliResult<Report> {
    parse_response_owned(resp.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let ok = Report::new(json!({"id": 3})).human("done").warnings(vec!["w".into()]);
        let r = parse_response(&response(&json!(1), &Ok(ok))).unwrap();
        assert_eq!(r.data["id"], 3);
        assert_eq!(r.human.as_deref(), Some("done"));
        assert_eq!(r.warnings, vec!["w".to_string()]);

        let e = CliError::new(Kind::NotFound, "No object 'X'").with_data(json!({"scene": "A"}));
        let resp = response(&json!(2), &Err(e));
        assert_eq!(resp["error"]["code"], -32011);
        assert_eq!(resp["error"]["data"]["token"], "NOT_FOUND");
        let back = parse_response(&resp).unwrap_err();
        assert_eq!(back.kind, Kind::NotFound);
        assert_eq!(back.data.unwrap()["scene"], "A");
    }

    #[test]
    fn requests() {
        let r = parse_request(&json!({"jsonrpc": "2.0", "id": 7, "method": "a.b"})).unwrap();
        assert_eq!(r.method, "a.b");
        assert!(r.params.is_object());
        assert!(parse_request(&json!({"jsonrpc": "1.0", "method": "a"})).is_err());
        let e = parse_request(&json!({"jsonrpc": "2.0", "id": 1, "method": "a", "params": [1]})).unwrap_err();
        assert_eq!(e["error"]["code"], INVALID_PARAMS);
    }
}
