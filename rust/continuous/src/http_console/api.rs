//! Both admin transports enter the same console dispatcher. The untrusted
//! path is data only. It is never resolved as a file or network address.
use crate::runtime::Handle;
use serde_json::{json, value::RawValue, Value};
use std::collections::HashMap;

pub(crate) type Reply = (u16, String);

fn decode(s: &str) -> Option<String> {
    let mut bytes = s.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                ((bytes.next()? as char).to_digit(16)? * 16
                    + (bytes.next()? as char).to_digit(16)?) as u8
            }
            _ => b,
        });
    }
    String::from_utf8(out).ok()
}
pub(crate) fn parse(url: &str) -> Result<(&str, Value), &'static str> {
    let (path, raw) = url.split_once('?').unwrap_or((url, ""));
    if url.len() > 16384
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains("..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        return Err("invalid_path");
    }
    let mut query = json!({});
    for pair in raw.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = decode(k).ok_or("invalid_query")?;
        if k.is_empty() || query.get(&k).is_some() {
            return Err("invalid_query");
        }
        query[k] = decode(v).ok_or("invalid_query")?.into();
    }
    Ok((path, query))
}
pub(crate) fn error(code: u16, message: &str) -> Reply {
    (code, json!({"ok":false,"error":message}).to_string())
}

// Inspect only the envelope. Keep escaped UTF-16 cuts inside result text
// byte-for-byte, including isolated surrogate escapes from the JS adapters.
pub(crate) fn status(raw: &str) -> u16 {
    let Ok(fields) = serde_json::from_str::<HashMap<String, &RawValue>>(raw) else {
        return 502;
    };
    if let Some(n) = fields
        .get("status")
        .and_then(|s| s.get().parse::<u16>().ok())
        .filter(|n| (400..600).contains(n))
    {
        return n;
    }
    let Some(err) = fields.get("error") else {
        return if fields.get("ok").is_some_and(|v| v.get() == "false") {
            400
        } else {
            200
        };
    };
    let e = err.get().trim_matches('"');
    match e {
        "not_initialized" | "history_disabled" | "host_unavailable" => 503,
        "unsupported_console_route" | "session_not_found" | "not_found" | "unknown_role" => 404,
        "session_busy" | "role_conflict" | "role_in_use" | "pending_send" | "invalid_stage" => 409,
        "history_failed" | "processing_failed" | "settings_store_failed" => 500,
        "scope_mismatch"
        | "credentials_not_allowed"
        | "online_updates_disabled"
        | "unsafe_settings_text" => 403,
        _ if e.ends_with("_denied") || e.ends_with("_forbidden") => 403,
        _ => 400,
    }
}
pub(crate) fn dispatch(
    handle: &Handle,
    method: &str,
    path: &str,
    query: Value,
    body: Value,
) -> Reply {
    if path.starts_with("/api/system/update") {
        return error(403, "online_updates_disabled");
    }
    if !path.starts_with("/api/") {
        return error(404, "not_found");
    }
    if !matches!(method, "GET" | "POST") {
        return error(405, "method_not_allowed");
    }
    if !body.is_object() || method == "GET" && body != json!({}) {
        return error(400, "invalid_body");
    }
    let request =
        json!({"op":"console","request":{"method":method,"path":path,"query":query,"body":body}});
    match handle.request(request) {
        Ok(raw) => match status(&raw) {
            502 => error(502, "invalid_host_result"),
            code => (code, raw),
        },
        Err("runtime_busy" | "runtime_closed") => error(503, "host_unavailable"),
        Err(reason) => {
            let raw = json!({"ok":false,"error":reason}).to_string();
            (status(&raw), raw)
        }
    }
}
