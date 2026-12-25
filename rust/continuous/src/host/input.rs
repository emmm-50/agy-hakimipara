use super::Result;
use crate::{js::js_to_number, sessions::canonical};
use serde_json::{json, Value};

// Only the trusted outer envelope can select the operation and the clock.
fn fields(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|obj| obj.keys().all(|k| names.contains(&k.as_str())))
}

fn sensitive(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(sensitive),
        Value::Object(o) => o.iter().any(|(k, v)| {
            let name = k.to_ascii_lowercase().replace(['_', '-'], "");
            matches!(
                name.as_str(),
                "authorization"
                    | "headers"
                    | "cookie"
                    | "setcookie"
                    | "token"
                    | "accesstoken"
                    | "refreshtoken"
                    | "agenttoken"
                    | "apikey"
                    | "password"
                    | "credential"
                    | "credentials"
                    | "secret"
                    | "privatekey"
                    | "sessionid"
            ) || sensitive(v)
        }),
        Value::String(s) => {
            s.to_ascii_lowercase().contains("bearer ") || s.contains("-----BEGIN PRIVATE KEY")
        }
        _ => false,
    }
}

pub(super) fn validate(input: &Value) -> Result<(&str, i64)> {
    if sensitive(input) {
        return Err("credentials_not_allowed");
    }
    let op = input["op"].as_str().ok_or("invalid_operation")?;
    let now = crate::js::safe_seq_i64(input.get("now"))
        .filter(|n| *n >= 0)
        .ok_or("invalid_clock")?;
    let allowed: &[&str] = match op {
        "init" | "configure" => &["op", "now", "config"],
        "tick" => &["op", "now"],
        "message" | "notice" => &["op", "now", "event"],
        "cliStream" | "complete" => &["op", "now", "turnId", "turn"],
        "toolCall" => &["op", "now", "turnId", "tool"],
        "confirm" | "confirmSend" => &[
            "op",
            "now",
            "turnId",
            "sendId",
            "affectionEval",
            "sent",
            "sentMessages",
            "deliveryUnknown",
            "sentMessageIds",
        ],
        "fail" => &["op", "now", "turnId", "kind"],
        "cancel" => &["op", "now", "turnId"],
        "console" => &["op", "now", "key", "request"],
        _ => return Err("invalid_operation"),
    };
    if !fields(input, allowed) {
        return Err("invalid_envelope");
    }
    if matches!(op, "complete" | "cliStream")
        && input.get("turn").is_some()
        && !fields(
            &input["turn"],
            &[
                "completed",
                "finalText",
                "events",
                "cliEvents",
                "model",
                "usage",
                "exitCode",
                "timedOut",
            ],
        )
    {
        return Err("invalid_result");
    }
    Ok((op, now))
}

pub(super) fn event_key(event: &Value) -> Result<String> {
    let Some(fields) = event.as_object() else {
        return Err("invalid_event");
    };
    if fields.keys().any(|k| {
        matches!(
            k.as_str(),
            "key"
                | "scope"
                | "sessionKey"
                | "turnId"
                | "policy"
                | "config"
                | "permissions"
                | "now"
                | "st"
                | "op"
                | "auditAllowed"
        ) || k.starts_with("can")
    }) {
        return Err("invalid_event");
    }
    let group = event
        .get("group_id")
        .or_else(|| event.get("groupId"))
        .filter(|v| !v.is_null());
    let (kind, id) = if let Some(id) = group {
        ("group", id)
    } else {
        (
            "private",
            event
                .get("user_id")
                .or_else(|| event.get("sender_id"))
                .unwrap_or(&event["sender"]["user_id"]),
        )
    };
    if !id.is_string() && !id.is_number() {
        return Err("invalid_event");
    }
    canonical(&format!("{kind}:{}", crate::js::js_to_string(id))).ok_or("invalid_event")
}

pub(super) fn config(v: &Value) -> Result<usize> {
    if !v["policy"].is_object()
        || !v["permissions"].is_object()
        || v["policy"]["selfUserId"].is_null()
    {
        return Err("invalid_config");
    }
    if v["permissions"]
        .as_object()
        .unwrap()
        .iter()
        .any(|(name, x)| !name.starts_with("can") || !x.is_boolean())
    {
        return Err("invalid_permissions");
    }
    for k in [
        "context",
        "contextRequest",
        "wake",
        "send",
        "wait",
        "proactive",
        "contextGuard",
        "mediaConfig",
    ] {
        if v.get(k).is_some_and(|x| !x.is_object()) {
            return Err("invalid_config");
        }
    }
    let raw = &v["maxConcurrentTurns"];
    let n = js_to_number(raw);
    Ok(if raw.is_null() || raw == "" || !n.is_finite() || n < 0. {
        2
    } else {
        n.round().min(16.) as usize
    })
}

pub(super) fn request(cfg: &Value, key: &str, op: &str, now: i64) -> Value {
    let mut v = cfg["permissions"].clone();
    for k in [
        "policy",
        "wake",
        "context",
        "contextRequest",
        "wait",
        "send",
        "proactive",
        "contextGuard",
        "mediaConfig",
        "repeatChain",
        "groupWelcome",
        "feedback",
        "sessionRole",
        "selfDisplayName",
        "autoReplyCheckMs",
        "clientLsMode",
        "affectionConfig",
        "groupStyleConfig",
        "groupStyleEntries",
        "slangConfig",
        "slangEntries",
        "longForward",
        "stickerConfig",
        "stickerEntries",
        "stickerRoll",
        "recordUsage",
        "directReplyEnabled",
    ] {
        if let Some(setting) = cfg.get(k) {
            v[k] = setting.clone();
        }
    }
    v["key"] = key.into();
    v["op"] = op.into();
    v["now"] = now.into();
    v["replyMode"] = "compact".into();
    if !v["contextRequest"].is_object() {
        v["contextRequest"] = json!({});
    }
    if !v["send"].is_object() {
        v["send"] = json!({});
    }
    let approved = cfg["send"]["auditAllowed"] == true;
    v["send"]["auditAllowed"] = approved.into();
    v["send"]["contentGuard"] = (cfg["send"]["contentGuard"] != false).into();
    v["auditAllowed"] = approved.into();
    v["canSendMessage"] = (approved && v["canSendMessage"] == true).into();
    v
}
