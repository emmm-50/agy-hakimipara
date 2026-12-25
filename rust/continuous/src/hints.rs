//! Prompt hints computed from the same authorized history as context recall.
use crate::address::directed_at_ai;
use crate::delay::looks_like_unfinished;
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num, JsKey};
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::Value;
use std::collections::HashSet;

fn session_key(input: &Value) -> String {
    let raw = input["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .or_else(|| input["st"]["key"].as_str())
        .unwrap_or_default();
    let key = js_trim(raw);
    if let Some((kind @ ("group" | "private"), digits)) = key.split_once(':') {
        if digits.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id) = digits.parse::<u64>() {
                if id > 0 && id <= MAX_SAFE_INTEGER as u64 {
                    return format!("{kind}:{id}");
                }
            }
        }
    }
    key.to_owned()
}

fn enabled(input: &Value, field: &str) -> bool {
    let wake = &input["wake"];
    input["contextRequest"][field]
        .as_bool()
        .or_else(|| {
            let key = session_key(input);
            if key.is_empty() {
                return None;
            }
            wake["sessionHintOverrides"][key.as_str()][field].as_bool()
        })
        .unwrap_or(wake[field] != false)
}

pub(crate) fn proactive(input: &Value) -> bool {
    enabled(input, "proactiveHintEnabled")
}

fn number_or(v: &Value, default: f64) -> f64 {
    let n = js_to_number(v);
    if n.is_nan() || n == 0.0 {
        default
    } else {
        n
    }
}

fn body(m: &Value, fields: &[&str]) -> String {
    fields
        .iter()
        .map(|&field| &m[field])
        .find(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default()
}

pub(crate) fn participation(input: &Value) -> String {
    if input["canReadRecent"] != true || !enabled(input, "participationHintEnabled") {
        return String::new();
    }
    let st = &input["st"];
    let now = num(input.get("now"));
    let (mut ai, mut others, mut burst, mut recent_ai) = (0, 0, 0, 0);
    let mut senders = HashSet::new();
    for m in st["recentMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| js_truthy(m))
    {
        let age = now - number_or(&m["time"], 0.0);
        if age >= 3_600_000.0 {
            continue;
        }
        if js_truthy(&m["isSelf"]) {
            ai += 1;
            if age < 120_000.0 {
                recent_ai += 1;
            }
        } else {
            others += 1;
            if age < 300_000.0 {
                burst += 1;
                let sender = [&m["sender"], &m["user_id"]]
                    .into_iter()
                    .find(|v| js_truthy(v))
                    .and_then(JsKey::from_value)
                    .unwrap_or_else(|| JsKey::String("?".into()));
                senders.insert(sender);
            }
        }
    }
    if ai + others == 0 {
        return String::new();
    }
    let direct = input["canReadUnread"] == true
        && st["unread"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|m| directed_at_ai(&body(m, &["plain", "text"])))
        });
    let people = senders.len();
    let hot_hint;
    let hint = if direct {
        "有人直接找你，优先回应；其余热闹可以挑着参与。"
    } else if recent_ai >= 2 {
        "你刚刚已经连回过好几次了，这轮可以少说，但别直接消失；有值得接的仍要自然接一句。"
    } else if now - number_or(&st["lastAiReplyAt"], 0.0) < 120_000.0 {
        "你刚说过话，先听一会儿；有能接住的话再自然接，不用硬等点名。"
    } else if ai >= 5 {
        "你最近发言偏多，这轮可以少说，但遇到真正想说的仍主动说。"
    } else if burst >= 10 || (burst >= 6 && people >= 3) {
        hot_hint = format!("群聊正热（近5分钟{burst}条/{people}人在聊），不用逐条关注；挑最值得接的一句主动参与，插不上再潜水。");
        &hot_hint
    } else if others >= 10 && ai == 0 {
        "群聊很热闹但没叫你，可以插一句有趣的，或只看不说。"
    } else if others < 3 && ai > 0 {
        "群聊有点冷，不要一个人撑场；但有想法时仍可主动抛一句。"
    } else if ai <= 1 && others >= 10 {
        "这轮可以简短接一句，别潜水；挑一个点参与。"
    } else {
        ""
    };
    let burst_text = if burst > 0 {
        format!("；近5分钟群聊 {burst} 条/{people}人")
    } else {
        String::new()
    };
    format!("【参与度参考】你最近 1 小时发言 {ai} 次，群友发言 {others} 条{burst_text}。{hint}")
}

pub(crate) fn quiet_hint(input: &Value) -> String {
    if input["canWaitMessages"] != true || input["canReadRecent"] != true {
        return String::new();
    }
    let st = &input["st"];
    let Some(last) = st["recentMessages"].as_array().and_then(|rows| {
        rows.iter()
            .rev()
            .find(|m| js_truthy(m) && !js_truthy(&m["isSelf"]))
    }) else {
        return String::new();
    };
    if !looks_like_unfinished(&body(last, &["tail", "plain", "text"])) {
        return String::new();
    }
    // The guide only reaches replyTimingV2 when suggestQuietMsV2 returns 12000.
    let wait = &input["wait"];
    let min = num(wait.get("minQuietAfterNewMs"));
    let min = if min.is_finite() {
        min.max(0.0)
    } else {
        10_000.0
    };
    let max = number_or(&wait["maxMs"], 600_000.0).min(120_000.0).max(min);
    let quiet = 12_000.0_f64.clamp(min, max);
    let incoming = if input["canReadUnread"] == true {
        &st["lastIncomingAt"]
    } else {
        &last["time"]
    };
    let at = js_to_number(incoming);
    let elapsed = if at.is_finite() && at > 0.0 {
        (num(input.get("now")) - at).max(0.0)
    } else {
        0.0
    };
    if quiet - elapsed > 2_000.0 {
        format!("对方可能还没说完，可用 qq_wait_for_messages(purpose=\"reply\", quietMs={quiet}) 等短暂停顿。")
    } else {
        String::new()
    }
}
