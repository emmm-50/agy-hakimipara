//! Authorized, offline wake-context excerpts. No credential or tool headers.
use std::borrow::Cow;
use std::collections::HashSet;

use crate::js::{js_to_number, js_trim, js_truthy, safe_seq_i64, JsKey};
use crate::{carry, recall, PreviewCuts};
use hakimi_bm25::compact::{dedupe_session_memory_injection, DedupeResult, MemoryLine};
use serde_json::{json, Value};

pub(crate) fn rotated(input: &Value) -> bool {
    js_truthy(&input["contextRequest"]["rotatedReason"])
}

// Recent history may contain another copy of an unread item. Removing just
// st.unread would still expose that item's contents to ranking and time hints.
fn authorized_input(input: &Value) -> Cow<'_, Value> {
    let unread = input["canReadUnread"] == true;
    let recent = input["canReadRecent"] == true;
    if unread && recent {
        return Cow::Borrowed(input);
    }
    let st = &input["st"];
    let mut filtered = json!({"st":{}});
    for k in ["now", "wake", "triggerSeq", "key"] {
        if let Some(v) = input.get(k) {
            filtered[k] = v.clone();
        }
    }
    for k in ["activeTopics", "pendingThoughts", "memberImpressions"] {
        if let Some(v) = st.get(k) {
            filtered["st"][k] = v.clone();
        }
    }
    if unread {
        filtered["st"]["unread"] = st["unread"].clone();
    } else if recent {
        let hidden = st["unread"].as_array().map_or(&[][..], Vec::as_slice);
        let ids: HashSet<_> = hidden
            .iter()
            .filter_map(|m| {
                m.get("messageId")
                    .filter(|v| js_truthy(v))
                    .and_then(JsKey::from_value)
            })
            .collect();
        let seqs: HashSet<_> = hidden
            .iter()
            .filter_map(|m| safe_seq_i64(m.get("seq")))
            .collect();
        filtered["st"]["recentMessages"] = Value::Array(
            st["recentMessages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| {
                    !safe_seq_i64(m.get("seq")).is_some_and(|s| seqs.contains(&s))
                        && !JsKey::from_value(&m["messageId"]).is_some_and(|id| ids.contains(&id))
                })
                .cloned()
                .collect(),
        );
    }
    Cow::Owned(filtered)
}

fn sqlite_memory(st: &Value, req: &Value, first: bool) -> DedupeResult {
    let raw = js_trim(req["sqliteMemory"].as_str().unwrap_or(""));
    let seen: Vec<_> = st["injectedMemoryLines"]
        .as_array()
        .filter(|_| !first)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let lines: Vec<_> = raw
        .split('\n')
        .map(|line| MemoryLine {
            raw: line.to_owned(),
            trimmed: js_trim(line).to_owned(),
        })
        .collect();
    dedupe_session_memory_injection(raw, !seen.is_empty(), &seen, &lines)
}

fn guide(input: &Value, reason: &str, packet: &Value, first: bool, time: String) -> String {
    let req = &input["contextRequest"];
    let key = input["key"].as_str().unwrap_or("");
    let mut wake = format!("【唤醒】{key} | {reason}");
    if let Some(through) = packet["readThroughSeq"].as_i64() {
        wake.push_str(&format!(" | readThroughSeq={through}"));
    }
    if packet["partial"] == true && input["canReadUnread"] == true {
        wake.push_str(" | 还有未读可补拉");
    }
    let mut lines = Vec::new();
    if !time.is_empty() {
        lines.push(time);
    }
    lines.push(wake);
    if first && req["directReplyEnabled"] != false {
        lines.push("【直出】普通回复只写正文，潜水只写 [SILENT]。".into());
    }
    if req["proactiveHintEnabled"] == true {
        lines.push("有能接的话题就自然接一句。".into());
    }
    lines.join("\n")
}

pub(crate) fn assemble(
    input: &Value,
    reason: &str,
    snapshot: &mut Value,
    cuts: &mut PreviewCuts<'_>,
) -> Value {
    let req = &input["contextRequest"];
    let first = rotated(input)
        || reason == "bootstrap"
        || !js_truthy(&input["st"]["bootstrapSent"])
        || req["first"] == true;
    let filtered = authorized_input(input);
    let st = &filtered["st"];
    let seq = safe_seq_i64(input.get("triggerSeq")).unwrap_or(0);
    let query = recall::context_query(st, seq, cuts);
    let memory = if first {
        recall::format_memory(st, &query, input["now"].as_i64().unwrap_or_default(), cuts)
    } else {
        String::new()
    };
    let packet = &mut snapshot["packet"];
    let carryover = if rotated(input) && input["canReadRecent"] == true && packet.is_object() {
        let max = req
            .get("carryoverMaxMessages")
            .filter(|v| !v.is_null())
            .map_or(14.0, js_to_number);
        carry::digest(input, packet, max.ceil().clamp(0.0, 40.0) as usize, cuts)
    } else {
        String::new()
    };
    let sqlite = sqlite_memory(&input["st"], req, first);
    let shared = js_trim(req["sharedMemory"].as_str().unwrap_or(""));
    let system_guide = guide(input, reason, packet, first, carry::time_line(&filtered));
    let mut text = [
        memory.as_str(),
        carryover.as_str(),
        shared,
        &sqlite.text,
        &system_guide,
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    if let Some(body) = snapshot["text"].as_str().filter(|s| !s.is_empty()) {
        text.push('\n');
        text.push_str(body);
    }
    json!({
        "first": first, "memory": memory, "carryover": carryover,
        "sharedMemory": shared, "sqliteMemory": sqlite.text, "addedLines": sqlite.added_lines,
        "systemGuide": system_guide, "text": text,
    })
}

pub(crate) fn record_memory(st: &mut Value, context: &Value, rotated: bool) {
    if rotated {
        st["injectedMemoryLines"] = Value::Array(Vec::new());
    }
    let Some(added) = context["addedLines"]
        .as_array()
        .filter(|list| !list.is_empty())
    else {
        return;
    };
    if !st["injectedMemoryLines"].is_array() {
        st["injectedMemoryLines"] = Value::Array(Vec::new());
    }
    if let Some(lines) = st["injectedMemoryLines"].as_array_mut() {
        for line in added {
            if !lines.contains(line) {
                lines.push(line.clone());
            }
        }
    }
}
