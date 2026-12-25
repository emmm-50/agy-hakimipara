//! Single-scope offline context management. A compacted conversation is
//! handed to the existing rotation path on the next successful preparation.
use crate::{
    js::{js_truthy, num},
    rotation,
};
use serde_json::{json, Value};

const FIELDS: [(&str, i64, i64, i64); 5] = [
    ("maxContextTokens", 65000, 15000, 500000),
    ("maxTurnsPerConv", 15, 3, 500),
    ("idleResetMinutes", 55, 0, 1440),
    ("idleMinTokens", 25000, 5000, 300000),
    ("carryoverMessages", 14, 0, 100),
];
pub(crate) fn guard_config(raw: &Value) -> Value {
    let mut cfg = json!({"enabled":raw.get("enabled").is_none_or(js_truthy)});
    for (k, default, min, max) in FIELDS {
        let n = num(raw.get(k));
        cfg[k] = if n.is_finite() {
            (n.round() as i64).clamp(min, max)
        } else {
            default
        }
        .into();
    }
    cfg
}
pub(crate) fn guard(input: &Value) -> Result<Value, &'static str> {
    let (method, path, body) = super::params(input)?;
    if path != "/api/context-guard" {
        return Err("unsupported_console_route");
    }
    let mut cfg = guard_config(&input["contextGuard"]);
    match method {
        "GET" if input["canReadStatus"] == true => {}
        "POST" if input["canManageContextGuard"] == true => {
            let patch = body.get("contextGuard").unwrap_or(body);
            let fields = patch
                .as_object()
                .filter(|v| !v.is_empty())
                .ok_or("invalid_context_guard")?;
            for (k, v) in fields {
                if cfg.get(k).is_none()
                    || (k == "enabled" && !v.is_boolean())
                    || (k != "enabled" && !v.is_number())
                {
                    return Err("invalid_context_guard");
                }
                cfg[k] = v.clone();
            }
            cfg = guard_config(&cfg);
        }
        _ => return Err("console_denied"),
    }
    Ok(json!({"ok":true,"contextGuard":cfg}))
}

pub(super) fn sessions(input: &Value) -> Value {
    let st = &input["st"];
    let mapped = input["sessionExists"] == true;
    let rows = if mapped {
        vec![json!({"key":input["key"],"context":rotation::stats(&st["contextStats"])})]
    } else {
        vec![]
    };
    json!({"ok":true,"sessions":rows,"contextGuard":guard_config(&input["contextGuard"])})
}

pub(super) fn compact(input: &mut Value) -> Value {
    let stats = rotation::stats(&input["st"]["contextStats"]);
    let tokens = stats["lastPromptTokens"].as_u64().unwrap_or_default();
    let turns = stats["convTurns"].as_u64().unwrap_or_default();
    let guard = guard_config(&input["contextGuard"]);
    if input["sessionExists"] != true {
        return json!({"ok":false,"error":"session_not_found"});
    }
    let skip = if input["onlyOverThreshold"] == true
        && tokens < guard["maxContextTokens"].as_u64().unwrap()
        && turns < guard["maxTurnsPerConv"].as_u64().unwrap()
    {
        Some("below_threshold")
    } else if tokens == 0 && turns == 0 {
        Some("already_clean")
    } else {
        None
    };
    if let Some(reason) = skip {
        return json!({"ok":true,"compactedCount":0,"compacted":[],"skipped":[{"key":input["key"],"reason":reason}]});
    }
    let n = stats["rotationCount"]
        .as_u64()
        .unwrap_or_default()
        .saturating_add(1);
    let mut next = rotation::stats(&Value::Null);
    next["rotationCount"] = n.into();
    next["lastTurnEndedAt"] = stats["lastTurnEndedAt"].clone();
    input["st"]["contextStats"] = next;
    json!({"ok":true,"compactedCount":1,"skipped":[],"compacted":[{"key":input["key"],"prevTokens":tokens,"prevTurns":turns,"rotationCount":n}]})
}
pub(super) fn reset(input: &mut Value) -> Value {
    if input["sessionExists"] != true {
        return json!({"ok":false,"error":"session_not_found"});
    }
    // Reset retires the full social conversation, including transient
    // read grants, unlike compact. The owner removes this one saved scope.
    input["st"] = crate::wake_config::initial(&input["wake"]);
    json!({"ok":true,"key":input["key"],"reset":true})
}
