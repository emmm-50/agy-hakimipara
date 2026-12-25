//! Pure message-turn orchestration mirroring silence judge, wake snapshot receipt,
//! direct-reply classification, and cursor-based unread acknowledgement.

use std::collections::HashSet;

use hakimi_bm25::direct;
use hakimi_bm25::outcome::{self, DirectReplyInput};
use hakimi_bm25::receipt::{self, ModelMessagesInput};
use hakimi_bm25::silence::{self, SilenceInput};
use serde_json::{json, Map, Value};

const DEFAULT_SILENCE_MODE: &str = "shadow";
const DEFAULT_SILENCE_THRESHOLD: f64 = 0.45;
const RECENT_SELF_WINDOW_MS: f64 = 3.0 * 60.0 * 1000.0;
const DEFAULT_MAX_BUBBLES: f64 = 8.0;

use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, raw_number, safe_seq_i64, JsKey};

fn truthy_id_key(value: Option<&Value>) -> Option<JsKey> {
    value.filter(|v| js_truthy(v)).and_then(JsKey::from_value)
}

fn round_to_2(x: f64) -> f64 {
    let rounded = (x * 100.0).round() / 100.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

pub(crate) fn normalize_silence_config(turn: &Value) -> (&str, f64) {
    let mode = match turn.get("mode").and_then(Value::as_str) {
        Some(m @ ("off" | "shadow" | "active")) => m,
        _ => DEFAULT_SILENCE_MODE,
    };
    let raw_th = turn.get("threshold").map_or(f64::NAN, js_to_number);
    let threshold = if raw_th.is_finite() {
        round_to_2(raw_th).clamp(0.1, 0.95)
    } else {
        DEFAULT_SILENCE_THRESHOLD
    };
    (mode, threshold)
}

pub(crate) fn raw_seq_array(st: Option<&Map<String, Value>>, field: &str) -> Vec<f64> {
    st.and_then(|o| o.get(field))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(|v| raw_number(Some(v))).collect())
        .unwrap_or_default()
}

fn has_recent_self(recent_messages: &[Value], now_ms: f64) -> bool {
    recent_messages.iter().any(|m| {
        if !m.get("isSelf").is_some_and(js_truthy) {
            return false;
        }
        let raw_time = m.get("time");
        let t = raw_time.filter(|v| js_truthy(v)).map_or(0.0, js_to_number);
        (now_ms - t) < RECENT_SELF_WINDOW_MS
    })
}

pub(crate) fn blocked(input: &Value, turn: &Value, reason: &str, is_direct: bool) -> bool {
    judge(input, turn, reason, is_direct).is_some_and(|d| d.blocked)
}
pub(crate) fn judge(
    input: &Value,
    turn: &Value,
    reason: &str,
    is_direct: bool,
) -> Option<silence::SilenceDecision> {
    let (mode, threshold) = normalize_silence_config(turn);
    if is_direct
        || input["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("private:"))
        || mode == "off"
    {
        return None;
    }
    let plain = js_to_string(&turn["plain"]);
    let recent = input["st"]["recentMessages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    Some(silence::evaluate_silence(SilenceInput {
        text: js_trim(&plain),
        reason,
        recent_self: has_recent_self(recent, raw_number(input.get("now"))),
        mode,
        threshold,
    }))
}

fn original_state(
    unread_seq_values: Vec<Value>,
    last_read_through_seq: i64,
    st: Option<&Map<String, Value>>,
) -> Value {
    let model_seen = st
        .and_then(|o| o.get("modelSeenSeqs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let shown_context = st
        .and_then(|o| o.get("shownContextSeqs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "unreadSeqs": unread_seq_values,
        "lastReadThroughSeq": last_read_through_seq,
        "modelSeenSeqs": model_seen,
        "shownContextSeqs": shown_context,
    })
}

/// Processes a single post-ingest message turn without performing any I/O.
pub(crate) fn process(input: &Value, cuts: &mut crate::PreviewCuts<'_>) -> Value {
    process_with_turn(input, &input["turn"], cuts)
}

/// Processes a single post-ingest message turn using the caller-supplied turn.
pub(crate) fn process_with_turn(
    input: &Value,
    turn: &Value,
    cuts: &mut crate::PreviewCuts<'_>,
) -> Value {
    let st = input.get("st").and_then(Value::as_object);

    let unread = st
        .and_then(|o| o.get("unread"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let recent_messages = st
        .and_then(|o| o.get("recentMessages"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let unread_seq_values: Vec<Value> = unread
        .iter()
        .map(|m| m.get("seq").cloned().unwrap_or(Value::Null))
        .collect();
    let last_unread_seq = raw_number(st.and_then(|o| o.get("lastUnreadSeq")));
    let last_read_through_seq =
        safe_seq_i64(st.and_then(|o| o.get("lastReadThroughSeq"))).unwrap_or(0);

    let reason = js_to_string(&turn["reason"]);
    let is_direct = js_truthy(&turn["isDirect"]);
    if !matches!(input["op"].as_str(), Some("deliver" | "prepare"))
        && blocked(input, turn, &reason, is_direct)
    {
        return json!({
            "blocked": true,
            "snapshot": Value::Null,
            "direct": Value::Null,
            "markedCount": 0,
            "state": original_state(unread_seq_values, last_read_through_seq, st),
        });
    }

    // Build the wake snapshot exactly once.
    let mut snapshot = crate::chain::snapshot(input, cuts);
    let context = input["contextRequest"]
        .is_object()
        .then(|| crate::context::assemble(input, &reason, &mut snapshot, cuts));
    let mut response = Map::new();
    if let Some(context) = context {
        response.insert("context".into(), context);
    }
    if input["delivered"] == false {
        // Planning a snapshot does not authorize receipts until delivery succeeds.
        response.extend([
            ("blocked".into(), Value::Bool(false)),
            ("snapshot".into(), snapshot),
            ("direct".into(), Value::Null),
            ("markedCount".into(), Value::from(0)),
            (
                "state".into(),
                original_state(unread_seq_values, last_read_through_seq, st),
            ),
        ]);
        return Value::Object(response);
    }

    // Collect only actually displayed messages: messages + recent + non-preview trigger.
    let mut visible: Vec<&Value> = Vec::new();
    if let Some(packet) = snapshot.get("packet").and_then(Value::as_object) {
        if let Some(msgs) = packet.get("messages").and_then(Value::as_array) {
            visible.extend(msgs.iter());
        }
        if let Some(recent) = packet.get("recent").and_then(Value::as_array) {
            visible.extend(recent.iter());
        }
        if let Some(trigger) = packet.get("trigger") {
            if js_truthy(trigger) && !trigger.get("preview").is_some_and(js_truthy) {
                visible.push(trigger);
            }
        }
    }

    // Preserve JS SameValueZero strict ID matching (number vs string) for reply quotes.
    let mut quoted: HashSet<JsKey> = HashSet::new();
    let mut message_seqs: Vec<f64> = Vec::with_capacity(visible.len());
    for msg in &visible {
        message_seqs.push(raw_number(msg.get("seq")));
        if let Some(id_key) = truthy_id_key(msg.get("replyToMessageId")) {
            quoted.insert(id_key);
        }
    }

    let recent_seqs = message_seqs_of(&input["st"]["recentMessages"]);
    let mut quoted_recent_seqs: Vec<f64> = Vec::new();
    for msg in recent_messages {
        let seq = raw_number(msg.get("seq"));
        if !quoted.is_empty() {
            if let Some(mid_key) = truthy_id_key(msg.get("messageId")) {
                if quoted.contains(&mid_key) {
                    quoted_recent_seqs.push(seq);
                }
            }
        }
    }

    let unread_raw_seqs: Vec<f64> = unread.iter().map(|m| raw_number(m.get("seq"))).collect();
    let previous = st.filter(|_| !crate::context::rotated(input));
    let initial_shown_context = raw_seq_array(previous, "shownContextSeqs");
    let initial_model_seen = raw_seq_array(previous, "modelSeenSeqs");

    // An absent snapshot must not prune receipts on a failed or skipped send.
    let mut shown = initial_shown_context;
    let mut seen = initial_model_seen;
    if !snapshot["packet"].is_null() {
        let noted = receipt::note_model_messages(ModelMessagesInput {
            recent_seqs: &recent_seqs,
            shown_context_seqs: &shown,
            message_seqs: &message_seqs,
            quoted_recent_seqs: &quoted_recent_seqs,
            unread_seqs: &unread_raw_seqs,
            model_seen_seqs: &seen,
            last_unread_seq,
            last_read_through_seq: last_read_through_seq as f64,
        });
        shown = noted
            .shown_context_seqs
            .into_iter()
            .map(|n| n as f64)
            .collect();
        // Carryover lines count only as shown history. They never authorize a receipt.
        for value in snapshot["packet"]["carryoverSeqs"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(seq) = safe_seq_i64(Some(value)) {
                if !shown.contains(&(seq as f64)) {
                    shown.push(seq as f64);
                }
            }
        }
        seen = noted
            .model_seen_seqs
            .into_iter()
            .map(|n| n as f64)
            .collect();
    }

    let direct_json = classify(input, turn);
    let sent = confirmed_messages(turn, &direct_json);
    let should_ack = direct_json["kind"] == "silent" || !sent.is_empty();
    let (marked_count, state) = if should_ack {
        let watermark = receipt::read_through_seq(
            &seen,
            &[],
            &unread_raw_seqs,
            last_unread_seq,
            last_read_through_seq as f64,
        );
        acknowledge(input, watermark, &shown, &seen, sent.len())
    } else if snapshot["packet"].is_null() {
        (
            0,
            original_state(unread_seq_values, last_read_through_seq, previous),
        )
    } else {
        (
            0,
            json!({
                "unreadSeqs": unread_seq_values,
                "lastReadThroughSeq": last_read_through_seq,
                "modelSeenSeqs": seen.iter().map(|&n|n as i64).collect::<Vec<_>>(),
                "shownContextSeqs": shown.iter().map(|&n|n as i64).collect::<Vec<_>>(),
            }),
        )
    };
    response.extend([
        ("blocked".to_owned(), Value::Bool(false)),
        ("snapshot".to_owned(), snapshot),
        ("direct".to_owned(), direct_json),
        ("markedCount".to_owned(), Value::from(marked_count)),
        ("state".to_owned(), state),
    ]);
    Value::Object(response)
}

// A local interception closes only the displayed cursor, never a tool
// failure or an external authorization rejection.
pub(crate) fn handled_without_send(result: &Value) -> bool {
    result["direct"]["kind"] == "silent" || result["sendPlan"]["error"] == "content_blocked"
}

pub(crate) fn confirmed_messages<'a>(turn: &'a Value, direct: &'a Value) -> &'a [Value] {
    if direct["kind"] != "reply" {
        return &[];
    }
    if let Some(sent) = turn["sentMessages"].as_array() {
        return sent;
    }
    if turn["sent"] == true {
        return direct["messages"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
    }
    &[]
}

pub(crate) fn recent_evictions(input: &Value, length: usize) -> usize {
    let raw = crate::js::num(input["context"].get("recentLimit"));
    let limit = if raw.is_nan() || raw == 0.0 {
        100.0
    } else {
        raw
    };
    ((length as f64 - limit) as usize).min(length)
}

pub(crate) fn classify(input: &Value, turn: &Value) -> Value {
    let key = js_to_string(&input["key"]);
    let completed = js_truthy(&turn["completed"]);
    let send_tool_succeeded = js_truthy(&turn["sendToolSucceeded"]);
    let had_explicit_mark_read = js_truthy(&turn["hadExplicitMarkRead"]);
    let had_explicit_wake_config = js_truthy(&turn["hadExplicitWakeConfig"]);
    let is_silent_turn = js_truthy(&turn["isSilentTurn"]);
    let final_text_raw = js_to_string(&turn["finalText"]);

    let consider_direct = outcome::should_consider_direct_reply(&DirectReplyInput {
        current_mode: "reserved2",
        direct_reply_enabled: true,
        completed,
        key: &key,
        is_silent_turn,
        send_tool_succeeded,
        had_explicit_mark_read,
        had_explicit_wake_config,
        final_text: js_trim(&final_text_raw),
    });

    let direct_classification = if consider_direct {
        let max_bubbles = match turn.get("maxBubbles") {
            None | Some(Value::Null) => DEFAULT_MAX_BUBBLES,
            Some(v) => js_to_number(v),
        };
        let text = if matches!(
            input["op"].as_str(),
            Some("event" | "incoming" | "deliver" | "complete")
        ) && input["turn"]["events"].is_array()
        {
            crate::plain::md_to_plain(&final_text_raw)
        } else {
            final_text_raw
        };
        Some(direct::classify_direct_reply_v2(&text, max_bubbles))
    } else {
        None
    };

    match &direct_classification {
        Some(res) => json!({
            "kind": res.kind.as_str(),
            "cleaned": res.cleaned,
            "messages": res.messages,
        }),
        None => Value::Null,
    }
}

fn message_seqs_of(messages: &Value) -> Vec<f64> {
    messages
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| raw_number(m.get("seq")))
        .collect()
}

pub(crate) fn watermark(st: &Value, seen: &Value) -> i64 {
    receipt::read_through_seq(
        &seen
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| raw_number(Some(v)))
            .collect::<Vec<_>>(),
        &[],
        &message_seqs_of(&st["unread"]),
        raw_number(st.get("lastUnreadSeq")),
        raw_number(st.get("lastReadThroughSeq")),
    )
}

pub(crate) fn acknowledge(
    input: &Value,
    watermark: i64,
    shown: &[f64],
    seen: &[f64],
    sent_count: usize,
) -> (u32, Value) {
    let st = &input["st"];
    let unread_raw_seqs = message_seqs_of(&st["unread"]);
    let last_unread_seq = raw_number(st.get("lastUnreadSeq"));
    let last_read_through_seq = safe_seq_i64(st.get("lastReadThroughSeq")).unwrap_or_default();
    let unread_seq_values: Vec<_> = st["unread"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m["seq"].clone())
        .collect();
    let mut recent_seqs = message_seqs_of(&st["recentMessages"]);
    // Self messages have no seq. Drop evicted recent references before acknowledgement.
    if sent_count > 0 {
        let evicted = recent_evictions(input, recent_seqs.len() + sent_count);
        recent_seqs.drain(..evicted.min(recent_seqs.len()));
    }
    let ack = receipt::acknowledge_messages(
        &unread_raw_seqs,
        Some(watermark as f64),
        last_unread_seq,
        last_read_through_seq as f64,
    );
    let kept_unread_raw: Vec<f64> = ack
        .keep_indices
        .iter()
        .map(|&idx| unread_raw_seqs[idx as usize])
        .collect();
    let kept_unread_values: Vec<Value> = ack
        .keep_indices
        .iter()
        .map(|&idx| unread_seq_values[idx as usize].clone())
        .collect();
    let refreshed = receipt::note_model_messages(ModelMessagesInput {
        recent_seqs: &recent_seqs,
        shown_context_seqs: &shown,
        message_seqs: &[],
        quoted_recent_seqs: &[],
        unread_seqs: &kept_unread_raw,
        model_seen_seqs: &seen,
        last_unread_seq,
        last_read_through_seq: ack.last_read_through_seq as f64,
    });
    (
        ack.removed_count,
        json!({
            "unreadSeqs": kept_unread_values,
            "lastReadThroughSeq": ack.last_read_through_seq,
            "modelSeenSeqs": refreshed.model_seen_seqs,
            "shownContextSeqs": refreshed.shown_context_seqs,
        }),
    )
}
