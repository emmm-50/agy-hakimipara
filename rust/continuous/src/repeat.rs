//! A session-local candidate with only text and numeric faces. Sending and recording success belong
//! to the host's ordinary authorization and confirmation path.
use crate::{
    content_guard,
    js::{js_trim, js_truthy, num, safe_seq_i64},
    route, speaker,
};
use hakimi_bm25::{pending::is_directed_wake_reason, trigger::has_at_all_without_explicit_self};
use serde_json::{json, Value};

fn setting(cfg: &Value, key: &str, default: i64, min: i64, max: i64) -> i64 {
    let n = num(cfg.get(key));
    if n.is_finite() {
        (n.round() as i64).clamp(min, max)
    } else {
        default
    }
}

fn rejected(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "cq:",
        "cq：",
        "图片",
        "视频",
        "语音",
        "合并转发",
        "转发消息",
        "动画表情",
        "表情",
        "文件",
        "引用",
        "卡片",
        "分享",
        "红包",
        "位置",
        "音乐",
        "markdown",
        "未知",
    ]
    .iter()
    .any(|p| lower.contains(&format!("[{p}")))
        || content_guard::sensitive(s)
}
fn payload(input: &Value, max: usize) -> Option<(String, String, Vec<Value>)> {
    // Construct new typed segments. Never forward untrusted extra fields.
    let mut parts = vec![];
    let mut buffer = String::new();
    let mut signature = String::new();
    let mut display = String::new();
    let mut cost = 0;
    let mut faces = 0;
    let flush = |raw: &mut String,
                 last: bool,
                 parts: &mut Vec<Value>,
                 signature: &mut String,
                 display: &mut String|
     -> Option<usize> {
        let text = if parts.is_empty() {
            raw.trim_start()
        } else {
            raw.as_str()
        };
        let text = if last { text.trim_end() } else { text };
        if text.is_empty() {
            raw.clear();
            return Some(0);
        }
        if (parts.is_empty() && text.starts_with(['/', '!', '！']))
            || text.contains(['\r', '\n', '\0'])
            || rejected(text)
        {
            return None;
        }
        let units = text.encode_utf16().count();
        parts.push(json!({"type":"text","data":{"text":text}}));
        display.push_str(text);
        signature.push_str(text);
        raw.clear();
        Some(units)
    };
    match &input["event"]["message"] {
        Value::Array(items) => {
            for item in items {
                let data = &item["data"];
                match item["type"].as_str() {
                    Some("text") => {
                        let text = data["text"].as_str()?;
                        if text.contains(['\r', '\n', '\0']) {
                            return None;
                        }
                        buffer.push_str(text);
                    }
                    Some("face") => {
                        faces += 1;
                        let raw = crate::js::js_to_string(&data["id"]);
                        let id = js_trim(&raw);
                        if faces > 10
                            || !(1..=6).contains(&id.len())
                            || !id.bytes().all(|b| b.is_ascii_digit())
                        {
                            return None;
                        }
                        cost +=
                            flush(&mut buffer, false, &mut parts, &mut signature, &mut display)?
                                + 2;
                        if cost > max {
                            return None;
                        }
                        signature.push_str(&format!("\0F:{id}\0"));
                        display.push_str(&format!("[表情{id}]"));
                        parts.push(json!({"type":"face","data":{"id":id}}));
                    }
                    _ => return None,
                }
            }
        }
        Value::String(s) => buffer = s.clone(),
        Value::Null => buffer = input["turn"]["plain"].as_str()?.to_owned(),
        _ => return None,
    }
    cost += flush(&mut buffer, true, &mut parts, &mut signature, &mut display)?;
    if !(2..=max).contains(&cost) || content_guard::sensitive(&display) {
        return None;
    }
    Some((signature, display, parts))
}
pub(crate) fn observe(input: &mut Value, reason: Option<&str>) -> Option<Value> {
    if !input["key"].as_str()?.starts_with("group:") {
        return None;
    }
    let cfg = &input["repeatChain"];
    if input["canRepeatChain"] != true
        || input["canSendMessage"] != true
        || input["auditAllowed"] != true
        || input["send"]["auditAllowed"] == false
        || cfg["enabled"] == false
        || input["roleState"]["mode"] == "silent"
        || js_truthy(&input["st"]["notInGroup"])
        || js_truthy(&input["st"]["postMuteWaitExplicitAt"])
        || crate::incoming::paused(input)
    {
        if let Some(st) = input["st"].as_object_mut() {
            st.remove("_repeatChain");
        }
        return None;
    }
    let sender = route::author(input.get("event"));
    let (fallback, own, mentions) = route::mentions(input);
    if sender.is_empty()
        || sender == own
        || sender == fallback
        || !input["related"].is_null()
        || speaker::configured_speaker_probability(input.get("wake"), &sender).is_some()
        || js_truthy(&input["quoteTargetIsSelf"])
        || reason.is_some_and(|r| r.starts_with("keyword:") || is_directed_wake_reason(r))
        || mentions.iter().any(|seg| seg.exact == own)
        || has_at_all_without_explicit_self(&mentions, &own, &fallback)
    {
        return None;
    }
    let now = safe_seq_i64(input.get("now"))?;
    let threshold = setting(cfg, "threshold", 3, 2, 10);
    let distinct = setting(cfg, "minDistinctUsers", 2, 1, 5) as usize;
    let cooldown = setting(cfg, "cooldownMs", 180000, 10000, 3600000);
    let candidate = payload(input, setting(cfg, "maxChars", 40, 10, 120) as usize);
    let state = &mut input["st"]["_repeatChain"];
    if !state.is_object() {
        *state = json!({});
    }
    let Some((signature, text, segments)) = candidate else {
        state["key"] = Value::Null;
        state["count"] = 0.into();
        state["users"] = json!([]);
        return None;
    };
    if state["key"] != signature {
        state["key"] = signature.clone().into();
        state["count"] = 0.into();
        state["users"] = json!([]);
        if state["repeatedKey"] != signature {
            state["repeatedKey"] = Value::Null;
        }
    }
    let count = (state["count"].as_i64().unwrap_or(0).clamp(0, 10) + 1).min(10);
    state["count"] = count.into();
    let users = state["users"].as_array_mut()?;
    // Five is the maximum configurable distinct-user threshold.
    if users.len() < 5 && !users.iter().any(|v| v == &sender) {
        users.push(sender.into());
    }
    if users.len() < distinct
        || count < threshold
        || state["repeatedKey"] == signature
        || now.saturating_sub(state["lastRepeatAt"].as_i64().unwrap_or_default()) < cooldown
    {
        return None;
    }
    state["repeatedKey"] = signature.clone().into();
    state["lastRepeatAt"] = now.into();
    Some(json!({"action":"repeat","text":text,"segments":segments}))
}
