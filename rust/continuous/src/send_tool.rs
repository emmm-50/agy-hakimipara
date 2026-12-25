//! Offline qq_send_message. A plan is a reservation, never transport evidence.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num_json, safe_seq_i64};
use crate::outbound::number;
use crate::{outbound, session_tools};
use serde_json::{json, Value};
use std::{collections::hash_map::RandomState, hash::BuildHasher};

fn messages(raw: &Value) -> Vec<String> {
    let parsed = raw
        .as_str()
        .map(js_trim)
        .filter(|s| s.starts_with(['[', '"']))
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let value = parsed.as_ref().unwrap_or(raw);
    match value {
        Value::String(s) if !js_trim(s).is_empty() => vec![js_trim(s).to_owned()],
        Value::Array(list) => list
            .iter()
            .map(|v| {
                // The JS route applies String(null) only to serialized arrays.
                if parsed.is_some() && v.is_null() {
                    "null".to_owned()
                } else {
                    js_trim(&js_to_string(v)).to_owned()
                }
            })
            .filter(|s| !s.is_empty())
            .collect(),
        _ => vec![],
    }
}

fn delays(input: &Value, send: &Value, batch: &[String]) -> Vec<Value> {
    let count = batch.len().saturating_sub(1);
    let min = number(&send["burstIntervalMinMs"], 300.).max(100.);
    let max = number(&send["maxGapMs"], 10000.).max(min);
    let clamp = |ms: f64| {
        num_json(
            (if ms.is_nan() || ms == 0. { min } else { ms })
                .round()
                .clamp(min, max),
        )
    };
    match input["gapMode"].as_str() {
        Some("fixed") => {
            if let Some(gaps) = input["gaps"].as_array().filter(|v| v.len() >= count) {
                return gaps
                    .iter()
                    .take(count)
                    .map(|v| clamp(js_to_number(v)))
                    .collect();
            }
            vec![
                clamp(number(
                    &input["gapMs"],
                    number(&send["burstIntervalMinMs"], 350.)
                ));
                count
            ]
        }
        Some("byLength") => {
            let base = number(&send["gapBaseMs"], 800.);
            let per_char = number(&send["gapPerCharMs"], 20.);
            batch
                .iter()
                .take(count)
                .map(|s| clamp(base + per_char * s.encode_utf16().count() as f64))
                .collect()
        }
        _ => outbound::delays(send, batch.len()),
    }
}

fn positive(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn reserve(input: &mut Value, basis: &mut Value, now: i64) -> Value {
    let fail = |status: i64, error: &str| json!({"ok":false,"status":status,"error":error});
    let send = &basis["send"];
    if basis["canSendMessage"] != true
        || input["canSendMessage"] != true
        || input["auditAllowed"] != true
        || send["auditAllowed"] == false
        || input["enabled"] == false
        || input["sessionAllowed"] == false
        || crate::incoming::paused(input)
        || input["roleState"]["mode"] == "silent"
        || js_truthy(&input["st"]["notInGroup"])
    {
        return fail(403, "tool_denied");
    }
    let standalone = input["op"] == "sendSticker";
    let mut batch = if standalone {
        Vec::new()
    } else {
        messages(&input["messages"])
    };
    if standalone && input.get("messages").is_some() {
        return fail(400, "invalid_sticker_message");
    }
    if !standalone
        && (send["contentGuard"] == true || input["send"]["contentGuard"] == true)
        && (crate::content_guard::blocked(&input["messages"])
            || crate::content_guard::blocked_batch(&batch))
    {
        return fail(403, "content_blocked");
    }
    let count = batch.len();
    if !standalone && count == 0 {
        return fail(400, "empty_messages");
    }
    if send["burstEnabled"] == false && count > 1 {
        return fail(403, "burst_disabled");
    }
    if count as f64 > outbound::max_bubbles(send) {
        return fail(400, "too_many_messages");
    }
    let max_chars = number(&send["maxMessageChars"], 500.).max(1.);
    if batch
        .iter()
        .any(|s| s.encode_utf16().count() as f64 > max_chars)
    {
        return fail(400, "message_too_long");
    }
    let mut gaps = delays(input, send, &batch);
    let mut sticker = None;
    let mut skipped = false;
    if standalone || input.get("stickerId").is_some() {
        if input["canSendSticker"] != true || basis["canSendSticker"] != true {
            return fail(403, "sticker_denied");
        }
        let Some(item) =
            crate::media::stickers::lookup(basis, input["stickerId"].as_str().unwrap_or(""))
        else {
            return fail(400, "invalid_sticker");
        };
        let gate = crate::media::stickers::gate(input, basis);
        if gate["allowed"] != true {
            if standalone {
                return json!({"ok":true,"sent":0,"failed":0,"skippedByProbability":true,"probability":gate["probability"]});
            }
            skipped = true;
        } else {
            if !standalone {
                gaps.push(900.into());
            }
            batch.push(format!(
                "[表情包:{}]",
                item["desc"].as_str().unwrap_or("表情")
            ));
            sticker = Some(item);
        }
    }
    // Include the separate sticker bubble in both rate budgets. No slot
    // is committed until all scope, mention and quote checks pass.
    let count = batch.len();
    let send = &basis["send"];
    let times = input["st"]["sendTimes"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if count as f64
        > outbound::remaining(times, now, &send["maxSendPerMinute"], 60000.).min(
            outbound::remaining(times, now, &send["maxSendPerHour"], 3600000.),
        )
    {
        return fail(429, "rate_limited");
    }

    let id = format!(
        "{:016x}",
        RandomState::new().hash_one((&input["turnId"], now))
    );
    let mut plan = json!({"now":now,"sendId":id,"delays":gaps});
    if let Some(item) = sticker {
        plan["sticker"] = item;
    }
    if skipped {
        plan["stickerSkippedByProbability"] = true.into();
    }
    plan["messages"] = batch.into();
    if js_truthy(&input["atUserId"]) {
        let at = js_to_string(&input["atUserId"]);
        if !input["key"]
            .as_str()
            .is_some_and(|s| s.starts_with("group:"))
            || !positive(&at)
        {
            return fail(400, "invalid_mention");
        }
        if basis["canAtMention"] != true || input["canAtMention"] != true {
            return fail(403, "mention_denied");
        }
        plan["atUserId"] = at.into();
    }
    let reply = js_to_string(&input["replyToMessageId"]);
    let reply = js_trim(&reply);
    if !reply.is_empty() {
        // Resolve within this session only. There is no external lookup fallback.
        if !positive(reply.strip_prefix('-').unwrap_or(reply))
            || !["recentMessages", "unread"].iter().any(|&field| {
                input["st"][field].as_array().is_some_and(|items| {
                    items.iter().any(|m| js_to_string(&m["messageId"]) == reply)
                })
            })
        {
            return fail(400, "invalid_reply_target");
        }
        plan["replyToMessageId"] = reply.into();
    }
    if !input["throughSeq"].is_null() {
        plan["throughSeq"] = input["throughSeq"].clone();
        plan["canMarkRead"] = (basis["canMarkRead"] == true && input["canMarkRead"] == true).into();
    }
    outbound::charge(&mut input["st"], now, count);
    json!({"ok":true,"plan":plan})
}

fn mark(input: &mut Value, plan: &Value, basis: &Value, out: &mut Value) {
    if plan["throughSeq"].is_null() {
        return;
    }
    if plan["canMarkRead"] != true
        || input["canMarkRead"] == false
        || safe_seq_i64(input.get("frozenThroughSeq")).is_none()
    {
        out["markReadSkipped"] = "mark_read_denied".into();
        return;
    }
    let mut request = json!({"op":"markRead","canMarkRead":true,"key":input["key"],"now":input["now"],
        "wake":basis["wake"],"throughSeq":plan["throughSeq"],"frozenThroughSeq":input["frozenThroughSeq"]});
    request["st"] = input["st"].take();
    let read = session_tools::process(&mut request);
    input["st"] = request["st"].take();
    if read["ok"] != true {
        out["markReadSkipped"] = read["error"].clone();
        return;
    }
    input["st"]["wakeConfig"]["confirmedBy"] = "send_message_through_seq".into();
    for name in ["markedCount", "unreadCount", "readThroughSeq"] {
        out[name] = read[name].clone();
    }
    out["markedRead"] = true.into();
    out["turnCompleted"] = true.into();
    out["nextAction"] = "已发并标已读，仅输出「。」结束。".into();
}

pub(crate) fn confirm(
    input: &mut Value,
    plan: &Value,
    basis: &Value,
) -> Result<Value, &'static str> {
    const INVALID: &str = "invalid_confirmation";
    if !plan["sendId"].is_string()
        || input["sendId"] != plan["sendId"]
        || js_to_number(&input["now"]) < js_to_number(&plan["now"])
    {
        return Err(INVALID);
    }
    let batch = plan["messages"].as_array().ok_or(INVALID)?;
    let sent = if let Some(values) = input.get("sentMessages") {
        let values = values.as_array().ok_or(INVALID)?;
        let mut remaining = batch.iter();
        if values.iter().any(|v| !remaining.any(|m| m == v)) {
            return Err(INVALID);
        }
        if let Some(flag) = input.get("sent") {
            if flag.as_bool() != Some(!values.is_empty()) {
                return Err(INVALID);
            }
        }
        values.as_slice()
    } else {
        match input["sent"].as_bool() {
            Some(true) => batch.as_slice(),
            Some(false) => &[],
            None => return Err(INVALID),
        }
    };
    let count = sent.len();
    let ids = if let Some(ids) = input.get("sentMessageIds") {
        let ids = ids.as_array().ok_or(INVALID)?;
        if ids.len() != count
            || ids
                .iter()
                .any(|v| !(v.is_null() || v.is_string() || v.is_number()))
        {
            return Err(INVALID);
        }
        ids.clone()
    } else {
        vec![Value::Null; count]
    };
    let failed = batch.len() - count;
    let mut out = json!({"ok":failed==0,"sent":count,"failed":failed,"sentMessages":sent,"sentMessageIds":ids});
    if plan["sticker"].is_object() && failed == 0 {
        out["sticker"] = plan["sticker"].clone();
    }
    if plan["stickerSkippedByProbability"] == true {
        out["stickerSkippedByProbability"] = true.into();
    }
    outbound::rollback(&mut input["st"], plan, count);
    if count > 0 {
        for field in [
            "preSleepWaitSatisfiedAt",
            "preSleepWaitObservedAt",
            "preSleepWaitAccumMs",
        ] {
            input["st"][field] = 0.into();
        }
    }
    // Partial delivery takes the route's catch path. Keep confirmed messages,
    // release only unused slots and leave the read cursor untouched.
    if failed > 0 {
        out["error"] = if count > 0 {
            "partial_send"
        } else {
            "send_failed"
        }
        .into();
    } else {
        mark(input, plan, basis, &mut out);
        if input["st"]["wakeConfig"].is_object() {
            input["st"]["wakeConfig"]["noActionCount"] = 0.into();
        }
        input["st"]["lastAiReplyAt"] = plan["now"].clone();
        input["st"]["lastActionAt"] = plan["now"].clone();
    }
    Ok(out)
}
