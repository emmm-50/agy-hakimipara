//! Offline direct replies only. The caller supplies permission and content-audit
//! decisions. This planner has no access to transport, credentials or tokens.
use crate::js::{js_to_number, num_json};
use hakimi_bm25::text::split_for_qq_cuts;
use serde_json::{json, Value};
use std::{collections::hash_map::RandomState, hash::BuildHasher};

pub(crate) fn number(v: &Value, default: f64) -> f64 {
    let n = js_to_number(v);
    if n.is_finite() && n != 0.0 {
        n
    } else {
        default
    }
}

pub(crate) fn max_bubbles(send: &Value) -> f64 {
    if send["burstEnabled"] == false {
        1.0
    } else {
        number(&send["burstMaxMessages"], 8.0).max(1.0)
    }
}

// The direct path always uses computeGapsV2(..., "auto"). Draw once per
// reservation so clients never need to reconstruct the schedule on confirm.
pub(crate) fn delays(send: &Value, count: usize) -> Vec<Value> {
    let min = number(&send["burstIntervalMinMs"], 300.0).max(100.0);
    let max = number(&send["maxGapMs"], 10000.0).max(min);
    let probability = number(&send["longGapProbability"], 0.0).clamp(0.0, 1.0);
    let random = RandomState::new();
    let draw = |index: usize, which: bool| {
        (random.hash_one((index, which)) >> 11) as f64 / (1u64 << 53) as f64
    };
    (1..count)
        .map(|i| {
            let (a, b) = if draw(i, false) < probability {
                (
                    number(&send["longGapMinMs"], 5000.0),
                    number(&send["longGapMaxMs"], 10000.0),
                )
            } else {
                (
                    number(&send["burstIntervalMinMs"], 350.0),
                    number(&send["burstIntervalMaxMs"], 900.0),
                )
            };
            let lo = a.min(b).max(100.0);
            let hi = a.max(b).max(100.0);
            num_json(
                (lo + draw(i, true) * (hi - lo + 1.0))
                    .floor()
                    .clamp(min, max),
            )
        })
        .collect()
}

pub(crate) fn remaining(times: &[Value], now: i64, limit: &Value, window: f64) -> f64 {
    let limit = js_to_number(limit);
    if limit > 0.0 {
        limit
            - times
                .iter()
                .filter(|t| now as f64 - js_to_number(t) < window)
                .count() as f64
    } else {
        f64::INFINITY
    }
}

fn repack(messages: &[&str], max_chars: usize) -> Vec<String> {
    let units: Vec<u16> = messages.join("\n").encode_utf16().collect();
    let mut start = 0;
    split_for_qq_cuts(&units, max_chars)
        .into_iter()
        .map(|end| {
            let part =
                String::from_utf16(&units[start..end]).expect("split_for_qq_cuts preserves pairs");
            start = end;
            part
        })
        .collect()
}

pub(crate) fn reserve(
    input: &mut Value,
    send: &Value,
    candidate: &mut Value,
    now: i64,
    may_send: bool,
) -> Value {
    if !send.is_object() || candidate["kind"] != "reply" {
        return Value::Null;
    }
    // Rejections must never return a sendable candidate, even on a rate error.
    let mut direct = candidate.take();
    if !may_send || send["auditAllowed"] == false || input["auditAllowed"] == false {
        return json!({"status":403,"error":"发送策略已拒绝"});
    }
    let times = input["st"]["sendTimes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let available = remaining(times, now, &send["maxSendPerMinute"], 60000.0).min(remaining(
        times,
        now,
        &send["maxSendPerHour"],
        3600000.0,
    ));
    let max_msgs = max_bubbles(send);
    let max_chars = number(&send["maxMessageChars"], 500.0).max(1.0);
    let messages: Vec<_> = direct["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let too_long = |s: &str| s.encode_utf16().count() as f64 > max_chars;
    if messages.len() as f64 > max_msgs.min(available) || messages.iter().any(|s| too_long(s)) {
        direct["messages"] = repack(&messages, max_chars as usize).into();
    }
    if (send["contentGuard"] == true || input["send"]["contentGuard"] == true)
        && crate::content_guard::blocked(&direct["messages"])
    {
        return json!({"status":403,"error":"content_blocked"});
    }
    let messages = direct["messages"].as_array().unwrap();
    let count = messages.len();
    if count == 0 || count as f64 > max_msgs {
        return json!({"status":400,"error":format!("最多发送 {max_msgs} 条")});
    }
    if messages.iter().any(|s| too_long(s.as_str().unwrap())) {
        return json!({"status":400,"error":format!("单条消息不能超过 {max_chars} 字")});
    }
    if count as f64 > available {
        return json!({"status":429,"error":"发送频率超限，请稍后再试"});
    }
    charge(&mut input["st"], now, count);
    *candidate = direct;
    json!({"now":now,"messages":candidate["messages"],"delays":delays(send, count)})
}

pub(crate) fn rollback(st: &mut Value, plan: &Value, sent_count: usize) {
    let (Some(messages), Some(times)) =
        (plan["messages"].as_array(), st["sendTimes"].as_array_mut())
    else {
        return;
    };
    let mut remaining = messages.len().saturating_sub(sent_count);
    times.retain(|t| {
        if remaining > 0 && *t == plan["now"] {
            remaining -= 1;
            false
        } else {
            true
        }
    });
}

pub(crate) fn charge(st: &mut Value, now: i64, count: usize) {
    let times = st["sendTimes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let kept = times.len().saturating_sub(500usize.saturating_sub(count));
    let mut reserved = times[kept..].to_vec();
    reserved.resize((reserved.len() + count).min(500), now.into());
    st["sendTimes"] = Value::Array(reserved);
}
