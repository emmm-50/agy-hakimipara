//! Opt-in CLI-style context guard. No transcript, conversation ID or token log.
use crate::js::{js_to_number, js_truthy, num, JsKey};
use serde_json::{json, Value};
use std::collections::HashMap;

const TURNS: &str = "convTurns";
const PROMPT: &str = "lastPromptTokens";
const ENDED: &str = "lastTurnEndedAt";
const FAILURES: &str = "failedTurnsSinceLastSuccess";
const ROTATIONS: &str = "rotationCount";

fn count(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}

pub(crate) fn stats(src: &Value) -> Value {
    let mut result = json!({});
    for field in [TURNS, PROMPT, ENDED, FAILURES, ROTATIONS] {
        result[field] = count(&src[field]).into();
    }
    result
}

fn limit(cfg: &Value, field: &str, default: u64, min: u64, max: u64) -> u64 {
    let n = num(cfg.get(field));
    if n.is_finite() {
        (n.round() as u64).clamp(min, max)
    } else {
        default
    }
}

fn reason(cfg: &Value, s: &Value, now: f64) -> Option<String> {
    if !cfg.get("enabled").is_none_or(js_truthy) {
        return None;
    }
    let tokens = count(&s[PROMPT]);
    let turns = count(&s[TURNS]);
    let max_tokens = limit(cfg, "maxContextTokens", 65000, 15000, 500000);
    let max_turns = limit(cfg, "maxTurnsPerConv", 15, 3, 500);
    // JS toFixed rounds exact ties upward. For one decimal the binary-exact
    // quarter ending in .25 is the only tie rounded down by Rust.
    let k = tokens as f64 / 1000.0;
    let k = if k.fract() == 0.25 { k + 0.05 } else { k };
    if tokens >= max_tokens {
        let cap = (max_tokens + 500) / 1000;
        return Some(format!("上下文达 {k:.1}k ≥ 上限 {cap}k"));
    }
    if turns >= max_turns {
        return Some(format!("连续对话达 {turns} 轮 ≥ 上限 {max_turns} 轮"));
    }
    let reset = limit(cfg, "idleResetMinutes", 55, 0, 1440);
    let ended = count(&s[ENDED]);
    let idle = (now - ended as f64) / 60000.0;
    if reset == 0 || ended == 0 || idle < reset as f64 {
        return None;
    }
    let minutes = idle.round() as u64;
    if tokens >= limit(cfg, "idleMinTokens", 25000, 5000, 300000) {
        return Some(format!("空闲 {minutes} 分钟防缓存过期全价重算 ({k:.1}k)"));
    }
    let failed = count(&s[FAILURES]);
    (failed > 0).then(|| format!("空闲 {minutes} 分钟且含 {failed} 次失败残骸，换新会话防冷重算"))
}

// Freeze the proposed counters on the private flight. Cancellation and expiry
// discard this proposal, including any reset, without changing session state.
pub(crate) fn apply(input: &mut Value) {
    let cfg = &input["contextGuard"];
    if !cfg.is_object() {
        return;
    }
    let carry = limit(cfg, "carryoverMessages", 14, 0, 100);
    let mut s = stats(&input["st"]["contextStats"]);
    let why = if input["_newContext"] == true && count(&s[TURNS]) > 0 {
        s[ROTATIONS] = count(&s[ROTATIONS]).saturating_add(1).into();
        for field in [TURNS, PROMPT, FAILURES] {
            s[field] = 0.into();
        }
        Some("new_model_context".to_string())
    } else if count(&s[TURNS]) == 0 {
        if crate::context::rotated(input) {
            None
        } else if count(&s[ROTATIONS]) > 0 {
            Some("persisted_compact".to_owned())
        } else {
            Some("fresh_underlying_conversation".to_owned())
        }
    } else if let Some(reason) = reason(cfg, &s, js_to_number(&input["now"])) {
        s[ROTATIONS] = count(&s[ROTATIONS]).saturating_add(1).into();
        for field in [TURNS, PROMPT, FAILURES] {
            s[field] = 0.into();
        }
        Some(reason)
    } else {
        None
    };
    let req = &mut input["contextRequest"];
    if req.is_object() {
        if let Some(why) = &why {
            req["rotatedReason"] = why.as_str().into();
        }
        req["carryoverMaxMessages"] = carry.into();
    }
    input["contextGuard"] = json!({"reason":why,"stats":s});
}

fn usage_of_event(event: &Value) -> Option<&Value> {
    let data = &event["data"];
    match event["type"].as_str()? {
        "assistant/message" if data.get("usage").is_some() => data.get("usage"),
        "assistant/message" | "assistant/attempt" => data["stream"]
            .as_array()?
            .iter()
            .rev()
            .find_map(|v| v.get("usage")),
        _ => None,
    }
}

// Match stream::collect's last closed turn. Each new sample replaces the
// previous one, including retries: the guard measures context, not total cost.
pub(crate) fn event_result(events: &Value, model: &mut Value) {
    let Some(events) = events.as_array() else {
        model["guardOutcome"] = if model["completed"] == true {
            "completed"
        } else {
            "failed"
        }
        .into();
        return;
    };
    let mut active = HashMap::new();
    let mut last = None;
    for event in events {
        let data = &event["data"];
        let Some(id) = data.get("turn").and_then(JsKey::from_value) else {
            continue;
        };
        match event["type"].as_str() {
            Some("turn/start") => {
                active.insert(id, None);
            }
            Some("turn/end") => {
                if let Some(sample) = active.remove(&id) {
                    last = Some((&data["reason"]["kind"], sample));
                }
            }
            _ => {
                if let Some(slot) = active.get_mut(&id) {
                    if let Some(raw) = usage_of_event(event).filter(|v| v.is_object()) {
                        *slot = Some((raw, &data["model"]));
                    }
                }
            }
        }
    }
    model["guardOutcome"] = Value::Null;
    if let Some((kind, sample)) = last {
        model["guardOutcome"] = kind.as_str().unwrap_or("failed").into();
        if !model["usage"].is_object() {
            if let Some((raw, name)) = sample {
                model["usage"] = raw.clone();
                if name.is_string() {
                    model["model"] = name.clone();
                }
            }
        }
    }
}

pub(crate) fn finish(input: &mut Value, usage: &Value, now: i64) {
    if !input["contextGuard"]["stats"].is_object() {
        return;
    }
    let mut s = input["contextGuard"]["stats"].take();
    let turns = count(&s[TURNS]);
    match input["turn"]["guardOutcome"].as_str() {
        Some("completed" | "empty") => {
            let n = js_to_number(&usage["promptTokenCount"]);
            if n.is_finite() && n > 0.0 {
                s[PROMPT] = (n.round() as u64).into();
            }
            s[TURNS] = turns.saturating_add(1).into();
            s[FAILURES] = 0.into();
            s[ENDED] = input["turn"]["guardEndedAt"]
                .as_i64()
                .unwrap_or(now)
                .max(0)
                .into();
        }
        None | Some("aborted") => return,
        _ if turns > 0 => s[FAILURES] = count(&s[FAILURES]).saturating_add(1).into(),
        _ => {}
    }
    input["st"]["contextStats"] = s;
}
