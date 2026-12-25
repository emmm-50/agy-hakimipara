//! Read-only transport views. The runtime first asks Host to authorize a
//! same-scope status request, including its current policy and console grants.
use super::{model, Platform, Result};
use serde_json::{json, Value};

pub(super) fn handles(path: &str) -> bool {
    matches!(
        path,
        "/api/status"
            | "/api/onebot/config"
            | "/api/onebot/contacts"
            | "/api/pending"
            | "/api/presets"
    )
}

fn unavailable(reason: &str) -> Value {
    json!({"ok":false,"error":reason,"status":501})
}

pub(super) fn project(
    req: &Value,
    config: &Value,
    platform: Option<&Platform>,
    pool: Option<&model::Pool>,
    status: &mut Value,
) -> Result<bool> {
    let request = &req["request"];
    let path = request["path"].as_str().unwrap_or_default();
    if request["method"] != "GET" || !handles(path) {
        return Ok(false);
    }
    if request["body"].as_object().is_some_and(|v| !v.is_empty()) {
        return Err("invalid_console_request");
    }
    if config["permissions"]["canUseConsole"] != true
        || config["permissions"]["canReadStatus"] != true
        || status["ok"] != true
        || status.get("error").is_some()
    {
        return Err("console_denied");
    }
    match path {
        "/api/status" => {
            status["onebot"] = platform.map(Platform::health).unwrap_or(Value::Null);
            status["modelConfigured"] = pool.is_some().into();
            status["dshReady"] = pool.is_some().into();
            status["dshConnected"] = pool.is_some_and(model::Pool::connected).into();
            if let Some(mode @ ("reserved2" | "closed-agent" | "chat" | "reserved")) =
                config["policy"]["mode"].as_str()
            {
                status["mode"] = mode.into();
            }
        }
        "/api/onebot/contacts" => {
            if config["permissions"]["canReadContacts"] != true
                || config["policy"]["canReadContacts"] == false
                || config["policy"]["tools"]["getContacts"] == false
                || config["policy"]["socialV2"]["tools"]["getContacts"] == false
            {
                return Err("console_denied");
            }
            *status = if platform.is_some() {
                json!({"ok":true,"readPlan":{"kind":"contacts"}})
            } else {
                unavailable("platform_not_configured")
            };
        }
        "/api/onebot/config" => {
            *status = platform
                .map(Platform::public_config)
                .unwrap_or_else(|| unavailable("platform_not_configured"))
        }
        "/api/presets" => *status = unavailable("presets_unavailable"),
        "/api/pending" => *status = unavailable("pending_approvals_unavailable"),
        _ => return Ok(false),
    }
    Ok(true)
}
