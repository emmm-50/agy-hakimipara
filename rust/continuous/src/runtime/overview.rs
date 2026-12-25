//! Read-only transport views. The runtime first asks Host to authorize a
//! same-scope status request, including its current policy and console grants.
use super::{model, Platform, Result};
use serde_json::{json, Value};

pub(super) fn handles(path: &str) -> bool {
    matches!(
        path,
        "/api/status"
            | "/api/onebot/config"
            | "/api/whitelist"
            | "/api/engine/model"
            | "/api/dsh/model"
            | "/api/permissions"
            | "/api/pending"
            | "/api/presets"
    )
}

fn unavailable(reason: &str) -> Value {
    json!({"ok":false,"error":reason,"status":501})
}

fn engine(pool: Option<&model::Pool>) -> Value {
    let Some(pool) = pool else {
        return unavailable("model_not_configured");
    };
    let info = pool.info();
    // Runtime model arguments can be file-like. Only display bare labels.
    let Some(name) = info["model"].as_str().filter(|s| {
        !s.is_empty()
            && !s.starts_with('.')
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) else {
        return unavailable("model_label_unavailable");
    };
    let effort = name
        .rsplit_once('-')
        .map(|(_, s)| s)
        .filter(|s| matches!(*s, "low" | "medium" | "high" | "xhigh" | "max"))
        .or_else(|| {
            info["effort"]
                .as_str()
                .filter(|s| matches!(*s, "low" | "medium" | "high" | "xhigh" | "max"))
        });
    json!({"ok":true,"backend":"rust-offline","model":name,"reasoningEffort":effort,
        "models":[{"id":name,"name":name}],"options":effort.into_iter().collect::<Vec<_>>(),
        "catalogSource":"configured","catalogProbed":false,"readOnly":true,
        "mode":info["mode"],"mcp":info["mcp"],"maxWarmProcesses":info["maxWarmProcesses"]})
}

fn keys(config: &Value, kind: &str) -> Vec<String> {
    let mut ids = vec![];
    for k in config["__overviewKeys"].as_array().into_iter().flatten() {
        let Some((prefix, id)) = k.as_str().and_then(|s| s.split_once(':')) else {
            continue;
        };
        if prefix == kind
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !ids.iter().any(|s| s == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn whitelist(config: &Value) -> Value {
    let groups = keys(config, "group");
    let mut private = keys(config, "private");
    let policy = &config["policy"];
    let owner = &policy["ownerQQ"];
    let owner = private
        .iter()
        .find(|id| owner == id.as_str() || owner.as_u64().is_some_and(|n| n.to_string() == **id))
        .cloned();
    // The implicit owner exception is not an explicit whitelist entry.
    if let Some(id) = &owner {
        let allow = policy["allow"]
            .get("private")
            .filter(|v| !v.is_null())
            .unwrap_or(&policy["allow"]["privates"]);
        if !allow
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v == id || v.as_u64().is_some_and(|n| n.to_string() == *id))
        {
            private.retain(|v| v != id);
        }
    }
    json!({"ok":true,"allow":{"groups":groups,"private":private},"ownerQQ":owner,"partial":true,"readOnly":true})
}

fn permissions(config: &Value) -> Value {
    let groups = keys(config, "group");
    let matrix = &config["policy"]["botPermissions"];
    let mut global = json!({});
    let mut auto = json!({});
    let mut overrides = json!({});
    // Only project the three autonomous actions actually routed through
    // this adapter. Other controls remain visibly unavailable.
    for name in [
        "sendText",
        "atMention",
        "atAll",
        "sendSticker",
        "sendImage",
        "sendPoke",
        "emojiLike",
        "deleteMsg",
        "sendForward",
    ] {
        let supported = matches!(name, "sendText" | "atMention" | "sendForward");
        global[name] = (supported && matrix["global"][name] != false).into();
        auto[name] = (supported && matrix["roles"]["autonomous"][name] != false).into();
        if supported {
            for id in &groups {
                if let Some(v) = matrix["groups"][id][name].as_bool() {
                    overrides[id][name] = v.into();
                }
            }
        }
    }
    json!({"ok":true,"config":{"global":global,"roles":{"autonomous":auto},"groups":overrides},
        "allowGroups":groups,"partial":true,"readOnly":true,"supportedActions":["sendText","atMention","sendForward"]})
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
            if let Some(mode @ ("reserved2" | "closed-agent" | "chat" | "reserved")) =
                config["policy"]["mode"].as_str()
            {
                status["mode"] = mode.into();
            }
        }
        "/api/onebot/config" => {
            *status = platform
                .map(Platform::public_config)
                .unwrap_or_else(|| unavailable("platform_not_configured"))
        }
        "/api/whitelist" => *status = whitelist(config),
        "/api/permissions" => *status = permissions(config),
        "/api/engine/model" | "/api/dsh/model" => *status = engine(pool),
        "/api/presets" => *status = unavailable("presets_unavailable"),
        "/api/pending" => *status = unavailable("pending_approvals_unavailable"),
        _ => return Ok(false),
    }
    Ok(true)
}
