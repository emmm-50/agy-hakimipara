//! Trimmed prompt sections used by buildWakePromptV2. The caller decides rotation.
use crate::chain::{find_v2_message_by_seq, msg_age_ms};
use crate::js::{js_to_string, js_trim, js_truthy, num, safe_seq_i64, JsKey};
use crate::view::{age, sanitize_str};
use crate::PreviewCuts;
use serde_json::Value;
use std::collections::HashSet;

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn thresholds(input: &Value) -> (f64, f64) {
    let minutes = |field: &str, default: f64, min: f64, max: f64| {
        let n = num(input["wake"].get(field));
        if n.is_finite() && n >= min {
            n.round().min(max)
        } else {
            default
        }
    };
    let chat = minutes("staleChatMinutes", 10., 1., 600.);
    let silent = minutes("staleSilentMinutes", 120., 5., 2880.).max(chat);
    (chat, silent)
}

// The caller supplies permission-filtered buffers for the time hint.
pub(crate) fn time_line(input: &Value) -> String {
    let unread = list(&input["st"]["unread"]);
    let recent = list(&input["st"]["recentMessages"]);
    let newest = find_v2_message_by_seq(unread, recent, input.get("triggerSeq")).or_else(|| {
        unread
            .iter()
            .rev()
            .chain(recent.iter().rev())
            .find(|m| js_truthy(m) && !js_truthy(&m["isSelf"]))
    });
    let Some(msg) = newest else {
        return String::new();
    };
    let now = num(input.get("now"));
    let elapsed = (now - num(msg.get("time"))) / 60_000.;
    let (chat, silent) = thresholds(input);
    let hint = if elapsed >= silent {
        "仅在明确找你且现在回答仍有用时回应。"
    } else if elapsed >= chat {
        "先确认话题是否仍在继续。"
    } else {
        return String::new();
    };
    format!(
        "【旧消息】消息发于 {} 前，{hint}",
        age(&msg["time"], now as i64)
    )
}

fn id(value: &Value) -> Option<JsKey> {
    js_truthy(value).then(|| JsKey::from_value(value)).flatten()
}

pub(crate) fn digest(
    input: &Value,
    packet: &mut Value,
    max_messages: usize,
    cuts: &mut PreviewCuts<'_>,
) -> String {
    let limit = max_messages.min(40);
    if limit == 0
        || !packet.is_object()
        || input["context"]["inlineWakeMessages"] == false
        || !js_truthy(&input["canReadRecent"])
    {
        return String::new();
    }
    // Even with getUnread disabled, exclude every unread record from recent.
    let unread = list(&input["st"]["unread"]);
    let recent = list(&input["st"]["recentMessages"]);
    let trigger = find_v2_message_by_seq(unread, recent, input.get("triggerSeq"));
    let mut excluded = HashSet::new();
    let mut excluded_ids = HashSet::new();
    let visible = list(&packet["messages"])
        .iter()
        .chain(list(&packet["recent"]))
        .chain(packet.get("trigger").filter(|m| !js_truthy(&m["preview"])));
    for msg in visible {
        excluded.extend(safe_seq_i64(msg.get("seq")));
        excluded_ids.extend(id(&msg["messageId"]));
        excluded_ids.extend(id(&msg["replyToMessageId"]));
    }
    for msg in unread.iter().chain(packet.get("trigger")).chain(trigger) {
        excluded.extend(safe_seq_i64(msg.get("seq")));
        excluded_ids.extend(id(&msg["messageId"]));
    }

    let focus = id(&packet["focusId"]);
    let group = input["key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map_or(js_truthy(&packet["isGroup"]) || focus.is_some(), |key| {
            key.starts_with("group:")
        });
    let target = focus.or_else(|| {
        trigger
            .filter(|msg| {
                js_truthy(&input["canReadUnread"]) || !unread.iter().any(|m| std::ptr::eq(m, *msg))
            })
            .and_then(|m| id(&m["userId"]))
    });
    let now = num(input.get("now"));
    let (chat, silent) = thresholds(input);
    let mut older = if js_truthy(&packet["focused"]) {
        list(&packet["recent"]).len()
    } else {
        0
    };
    let mut fresh = 0;
    let mut selected = 0;
    let mut remaining = 2200;
    let mut lines = Vec::new();
    for msg in recent.iter().rev() {
        if selected == limit {
            break;
        }
        let seq = safe_seq_i64(msg.get("seq"));
        let mid = id(&msg["messageId"]);
        if !js_truthy(msg)
            || seq.is_some_and(|n| excluded.contains(&n))
            || mid.as_ref().is_some_and(|k| excluded_ids.contains(k))
        {
            continue;
        }
        if group {
            let elapsed = msg_age_ms(msg, now);
            if js_truthy(&msg["recalled"])
                || js_truthy(&msg["isRecalled"])
                || elapsed > silent * 60_000.
            {
                continue;
            }
            let hit = target.is_some()
                && (id(&msg["userId"]) == target || id(&msg["relatedSpeaker"]["id"]) == target);
            if elapsed > chat * 60_000. {
                if older >= 2 || !hit {
                    continue;
                }
                older += 1;
            } else {
                if js_truthy(&packet["focusId"]) && fresh >= 4 && !hit {
                    continue;
                }
                fresh += 1;
            }
        }
        // JS selects before rendering: even an empty body consumes one slot.
        selected += 1;
        excluded.extend(seq);
        excluded_ids.extend(mid);
        let raw = [&msg["plain"], &msg["text"]]
            .into_iter()
            .find(|v| js_truthy(v))
            .map(js_to_string)
            .unwrap_or_default();
        let body = cuts.slice(&sanitize_str(&raw), 140);
        if body.is_empty() {
            continue;
        }
        let who = if js_truthy(&msg["isSelf"]) {
            "【你】".to_owned()
        } else {
            let owner = if js_truthy(&msg["isOwner"]) {
                "[管理员]"
            } else {
                ""
            };
            let sender = if js_truthy(&msg["sender"]) {
                sanitize_str(&js_to_string(&msg["sender"]))
            } else {
                "群友".into()
            };
            format!("{owner}{sender}")
        };
        let line = format!("- {who}：{body}");
        let len = line.encode_utf16().count();
        if len > remaining {
            break;
        }
        lines.push(line);
        remaining = remaining.saturating_sub(len + 1);
        // Receipt order is newest first, display order oldest first. Never mark unread.
        if let Some(n) = seq {
            if packet["carryoverSeqs"].is_null() {
                packet["carryoverSeqs"] = Value::Array(Vec::new());
            }
            if let Some(seqs) = packet["carryoverSeqs"].as_array_mut() {
                seqs.push(n.into());
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    lines.reverse();
    format!("【前情对话接力（上一段超长上下文已自动归档瘦身，以下是最近 {} 条已读对话供承接语境）】\n{}", lines.len(), js_trim(&lines.join("\n")))
}
