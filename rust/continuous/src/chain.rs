//! Pure Rust wake snapshot chain aligned with `buildWakeSnapshotV2`.
use std::collections::HashSet;

use hakimi_bm25::receipt::read_through_seq;
use hakimi_bm25::snapshot::{plan_wake_snapshot, SnapshotPlanInput};
use serde_json::{json, Map, Value};

use crate::budget::{render, Budget};
use crate::view::{age, clock, compact};

use crate::js::{js_to_number, js_to_string, js_truthy, raw_number, safe_seq_i64, JsKey};

fn opt_num(value: Option<&Value>) -> Option<f64> {
    match value {
        None | Some(Value::Null) => None,
        Some(v) => Some(js_to_number(v)),
    }
}

/// JS strict equality (`===`) on optional JSON object properties.
fn js_strict_eq_opt(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x == y,
        (Some(Value::String(x)), Some(Value::String(y))) => x == y,
        (Some(Value::Number(x)), Some(Value::Number(y))) => match (x.as_f64(), y.as_f64()) {
            (Some(xf), Some(yf)) => xf == yf,
            _ => false,
        },
        _ => false,
    }
}

fn js_or_text(first: Option<&Value>, second: Option<&Value>) -> String {
    if let Some(v) = first.filter(|v| js_truthy(v)) {
        return js_to_string(v);
    }
    if let Some(v) = second.filter(|v| js_truthy(v)) {
        return js_to_string(v);
    }
    String::new()
}

pub(crate) fn msg_age_ms(msg: &Value, now: f64) -> f64 {
    let t = msg.get("time").map(js_to_number).unwrap_or(f64::NAN);
    if t.is_finite() && t > 0.0 {
        let diff = now - t;
        if diff.is_nan() {
            f64::NAN
        } else if diff > 0.0 {
            diff
        } else {
            0.0
        }
    } else {
        f64::INFINITY
    }
}

pub(crate) fn find_v2_message_by_seq<'a>(
    unread: &'a [Value],
    recent_messages: &'a [Value],
    seq_val: Option<&Value>,
) -> Option<&'a Value> {
    let target = safe_seq_i64(seq_val)?;
    for list in [unread, recent_messages] {
        for m in list {
            if js_truthy(m) && safe_seq_i64(m.get("seq")) == Some(target) {
                return Some(m);
            }
        }
    }
    None
}

fn is_preview_trigger(trigger: &Value) -> bool {
    trigger.get("preview").is_some_and(js_truthy)
}

fn insert_truthy_key(set: &mut HashSet<JsKey>, value: Option<&Value>) {
    if let Some(v) = value.filter(|v| js_truthy(v)) {
        if let Some(k) = JsKey::from_value(v) {
            set.insert(k);
        }
    }
}

fn insert_safe_seq(set: &mut HashSet<i64>, value: Option<&Value>) {
    if let Some(seq) = safe_seq_i64(value) {
        set.insert(seq);
    }
}

pub(crate) fn snapshot(input: &Value, cuts: &mut crate::PreviewCuts<'_>) -> Value {
    let st = input.get("st").filter(|v| v.is_object());
    let ctx = input.get("context").filter(|v| v.is_object());
    let wake_cfg = input.get("wake").filter(|v| v.is_object());

    let allow_unread = input.get("canReadUnread").is_some_and(js_truthy);
    let allow_recent = input.get("canReadRecent").is_some_and(js_truthy);
    let include_recent = !crate::context::rotated(input)
        && input.get("includeRecent").map(js_truthy).unwrap_or(true);
    let focus_id = input.get("focusId").unwrap_or(&Value::Null);
    let has_focus = js_truthy(focus_id);
    let trigger_seq_val = input.get("triggerSeq");
    let now = input
        .get("now")
        .and_then(Value::as_i64)
        .or_else(|| {
            input
                .get("now")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| v as i64)
        })
        .unwrap_or(0);
    let now_f64 = now as f64;
    let key = input
        .get("key")
        .filter(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default();

    let unread: &[Value] = st
        .and_then(|s| s.get("unread"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let recent_messages: &[Value] = st
        .and_then(|s| s.get("recentMessages"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut recent_self_times = Vec::new();
    for m in recent_messages {
        if m.get("isSelf").is_some_and(js_truthy) {
            recent_self_times.push(m.get("time").map(js_to_number).unwrap_or(f64::NAN));
        }
    }

    let focus_at = if has_focus {
        let focus_prop = js_to_string(focus_id);
        st.and_then(|s| s.get("speakerActivity"))
            .and_then(Value::as_object)
            .and_then(|act| act.get(&focus_prop))
            .and_then(|entry| entry.get("focusAt"))
            .filter(|v| js_truthy(v))
            .map(js_to_number)
            .unwrap_or(0.0)
    } else {
        0.0
    };

    let plan = plan_wake_snapshot(&SnapshotPlanInput {
        inline_wake_messages: match ctx.and_then(|c| c.get("inlineWakeMessages")) {
            Some(Value::Bool(false)) => Some(false),
            _ => None,
        },
        can_read_unread: allow_unread,
        can_read_recent: allow_recent,
        include_recent,
        wake_max_chars: opt_num(ctx.and_then(|c| c.get("wakeMaxChars"))),
        wake_message_limit: opt_num(ctx.and_then(|c| c.get("wakeMessageLimit"))),
        wake_recent_limit: opt_num(ctx.and_then(|c| c.get("wakeRecentLimit"))),
        stale_chat_minutes: opt_num(wake_cfg.and_then(|w| w.get("staleChatMinutes"))),
        stale_silent_minutes: opt_num(wake_cfg.and_then(|w| w.get("staleSilentMinutes"))),
        speaker_warm_window_ms: opt_num(wake_cfg.and_then(|w| w.get("speakerWarmWindowMs"))),
        has_focus,
        now: now_f64,
        last_self_sent_at: st
            .and_then(|s| s.get("lastSelfSentAt"))
            .filter(|v| js_truthy(v))
            .map(js_to_number)
            .unwrap_or(0.0),
        last_ai_reply_at: st
            .and_then(|s| s.get("lastAiReplyAt"))
            .filter(|v| js_truthy(v))
            .map(js_to_number)
            .unwrap_or(0.0),
        focus_at,
        recent_self_times,
        key,
    });

    if !plan.enabled {
        return json!({
            "packet": Value::Null,
            "text": "",
        });
    }

    let max_chars = plan.max_chars as usize;
    let trigger_seq_gt_zero = trigger_seq_val.is_some_and(|v| js_to_number(v) > 0.0);
    let budget_trigger_seq = if trigger_seq_gt_zero {
        safe_seq_i64(trigger_seq_val).unwrap_or(0)
    } else {
        0
    };

    let mut budget = Budget::new(plan.cold, budget_trigger_seq);
    let mut messages: Vec<Value> = Vec::new();
    let mut recent: Vec<Value> = Vec::new();
    let mut trigger_val: Option<Value> = None;

    let newest_incoming = unread
        .iter()
        .rev()
        .find(|m| js_truthy(m) && !m.get("isSelf").is_some_and(js_truthy));
    let newest_ago = newest_incoming
        .map(|m| age(m.get("time").unwrap_or(&Value::Null), now))
        .unwrap_or_default();

    if allow_unread {
        // Oldest unread first: a budget cutoff must not silently acknowledge unseen messages.
        for msg in unread.iter().take(plan.max_unread as usize) {
            let compacted = compact(msg, now);
            budget.push_unread(&compacted);
            if budget.len() <= max_chars {
                messages.push(compacted);
            } else {
                budget.pop_unread();
                break;
            }
        }
    }

    let trigger =
        find_v2_message_by_seq(unread, recent_messages, trigger_seq_val).or(newest_incoming);
    if allow_unread {
        if let Some(trig_raw) = trigger {
            let already_in_messages = messages
                .iter()
                .any(|m| js_strict_eq_opt(m.get("seq"), trig_raw.get("seq")));
            if !already_in_messages {
                let mut current = compact(trig_raw, now);
                budget.set_trigger(Some(&current));
                if budget.len() > max_chars {
                    let mut preview = Map::new();
                    for field in ["seq", "messageId", "hasMedia"] {
                        if let Some(v) = current.get(field) {
                            preview.insert(field.to_owned(), v.clone());
                        }
                    }
                    let sender_full = current
                        .get("sender")
                        .filter(|v| js_truthy(v))
                        .map(js_to_string)
                        .unwrap_or_default();
                    preview.insert(
                        "sender".to_owned(),
                        Value::String(cuts.slice(&sender_full, 24)),
                    );
                    for field in ["ago", "at"] {
                        if let Some(v) = current.get(field) {
                            preview.insert(field.to_owned(), v.clone());
                        }
                    }
                    let text_full = js_or_text(current.get("plain"), current.get("text"));
                    preview.insert("text".to_owned(), Value::String(cuts.slice(&text_full, 80)));
                    if let Some(Value::Array(fwd)) = current.get("forwardIds") {
                        preview.insert(
                            "forwardIds".to_owned(),
                            Value::Array(fwd.iter().take(1).cloned().collect()),
                        );
                    }
                    preview.insert("preview".to_owned(), Value::Bool(true));

                    current = Value::Object(preview);
                    budget.set_trigger(Some(&current));

                    while messages.len() > 1 && budget.len() > max_chars {
                        messages.pop();
                        budget.pop_unread();
                    }

                    if budget.len() > max_chars {
                        if let Some(obj) = current.as_object_mut() {
                            obj.remove("sender");
                            let shrunk = obj
                                .get("text")
                                .and_then(Value::as_str)
                                .map(|s| cuts.slice(s, 32))
                                .unwrap_or_default();
                            obj.insert("text".to_owned(), Value::String(shrunk));
                        }
                        budget.set_trigger(Some(&current));

                        if !messages.is_empty() && budget.len() > max_chars {
                            let oldest = &messages[0];
                            let mut clipped = Map::new();
                            for field in ["seq", "messageId", "hasMedia", "at"] {
                                if let Some(v) = oldest.get(field) {
                                    clipped.insert(field.to_owned(), v.clone());
                                }
                            }
                            let oldest_text = js_or_text(oldest.get("plain"), oldest.get("text"));
                            clipped.insert(
                                "text".to_owned(),
                                Value::String(cuts.slice(&oldest_text, 48)),
                            );
                            let clipped_val = Value::Object(clipped);
                            budget.pop_unread();
                            budget.push_unread(&clipped_val);
                            messages[0] = clipped_val;
                        }
                    }
                }
                trigger_val = Some(current);
            }
        }
    }

    if plan.should_read_recent {
        let mut seen_seqs: HashSet<i64> = HashSet::new();
        let mut seen_ids: HashSet<JsKey> = HashSet::new();

        for m in unread {
            insert_safe_seq(&mut seen_seqs, m.get("seq"));
            insert_truthy_key(&mut seen_ids, m.get("messageId"));
        }
        for m in &messages {
            insert_safe_seq(&mut seen_seqs, m.get("seq"));
            insert_truthy_key(&mut seen_ids, m.get("messageId"));
            insert_truthy_key(&mut seen_ids, m.get("replyToMessageId"));
        }
        if let Some(ref trig) = trigger_val {
            insert_safe_seq(&mut seen_seqs, trig.get("seq"));
            insert_truthy_key(&mut seen_ids, trig.get("messageId"));
            if !is_preview_trigger(trig) {
                insert_truthy_key(&mut seen_ids, trig.get("replyToMessageId"));
            }
        }

        let mut shown_context_seqs: HashSet<JsKey> = HashSet::new();
        if let Some(arr) = st
            .filter(|_| !crate::context::rotated(input))
            .and_then(|s| s.get("shownContextSeqs"))
            .and_then(Value::as_array)
        {
            for item in arr {
                if let Some(k) = JsKey::from_value(item) {
                    shown_context_seqs.insert(k);
                }
            }
        }

        let recent_limit = plan.recent_limit as usize;
        let mut older = 0usize;
        for m in recent_messages.iter().rev() {
            if recent.len() >= recent_limit {
                break;
            }
            if !js_truthy(m) {
                continue;
            }
            if let Some(seq) = safe_seq_i64(m.get("seq")) {
                if seen_seqs.contains(&seq) {
                    continue;
                }
            }
            if let Some(k) = m.get("seq").and_then(JsKey::from_value) {
                if shown_context_seqs.contains(&k) {
                    continue;
                }
            }
            if let Some(mid) = m.get("messageId").filter(|v| js_truthy(v)) {
                if let Some(k) = JsKey::from_value(mid) {
                    if seen_ids.contains(&k) {
                        continue;
                    }
                }
            }

            let age_ms = if plan.cold {
                let matches_focus = js_strict_eq_opt(m.get("userId"), Some(focus_id))
                    || js_strict_eq_opt(
                        m.get("relatedSpeaker").and_then(|rs| rs.get("id")),
                        Some(focus_id),
                    );
                if !matches_focus {
                    continue;
                }
                let a = msg_age_ms(m, now_f64);
                if a > plan.silent_ms || (a > plan.chat_ms && older >= 2) {
                    continue;
                }
                a
            } else {
                0.0
            };

            let compacted = compact(m, now);
            budget.push_recent(&compacted);
            if budget.len() > max_chars {
                budget.pop_recent();
                continue;
            }
            recent.push(compacted);
            if plan.cold && age_ms > plan.chat_ms {
                older += 1;
            }
            insert_safe_seq(&mut seen_seqs, m.get("seq"));
            insert_truthy_key(&mut seen_ids, m.get("messageId"));
            insert_truthy_key(&mut seen_ids, m.get("replyToMessageId"));
        }
        recent.reverse();
    }

    // Compute readThroughSeq exactly once at the end; preview trigger never raises it.
    let model_seen_seqs: Vec<f64> = st
        .filter(|_| !crate::context::rotated(input))
        .and_then(|s| s.get("modelSeenSeqs"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(|v| raw_number(Some(v))).collect())
        .unwrap_or_default();
    let unread_seqs: Vec<f64> = unread.iter().map(|m| raw_number(m.get("seq"))).collect();
    let mut additional_seqs: Vec<f64> =
        Vec::with_capacity(messages.len() + recent.len() + usize::from(trigger_val.is_some()));
    for m in &messages {
        additional_seqs.push(raw_number(m.get("seq")));
    }
    for m in &recent {
        additional_seqs.push(raw_number(m.get("seq")));
    }
    if let Some(ref trig) = trigger_val {
        if !is_preview_trigger(trig) {
            additional_seqs.push(raw_number(trig.get("seq")));
        }
    }
    let last_unread_seq = raw_number(st.and_then(|s| s.get("lastUnreadSeq")));
    let last_read_through_seq = raw_number(st.and_then(|s| s.get("lastReadThroughSeq")));
    let read_through = read_through_seq(
        &model_seen_seqs,
        &additional_seqs,
        &unread_seqs,
        last_unread_seq,
        last_read_through_seq,
    );

    let included_unread_count = messages.len();
    let unread_count = unread.len();
    let partial = included_unread_count < unread_count;

    let mut packet_map = Map::new();
    packet_map.insert("messages".to_owned(), Value::Array(messages));
    packet_map.insert("recent".to_owned(), Value::Array(recent));
    packet_map.insert("now".to_owned(), Value::String(clock(now)));
    if !newest_ago.is_empty() {
        packet_map.insert("newestAgo".to_owned(), Value::String(newest_ago));
    }
    if trigger_seq_gt_zero {
        if let Some(v) = trigger_seq_val {
            packet_map.insert("triggerSeq".to_owned(), v.clone());
        }
    }
    packet_map.insert("unreadCount".to_owned(), json!(unread_count));
    packet_map.insert(
        "includedUnreadCount".to_owned(),
        json!(included_unread_count),
    );
    packet_map.insert("readThroughSeq".to_owned(), json!(read_through));
    packet_map.insert("partial".to_owned(), Value::Bool(partial));
    if let Some(trig) = trigger_val {
        packet_map.insert("trigger".to_owned(), trig);
    }
    if plan.should_read_recent {
        packet_map.insert("focused".to_owned(), Value::Bool(plan.cold));
    }
    packet_map.insert(
        "focusId".to_owned(),
        if has_focus {
            focus_id.clone()
        } else {
            Value::Null
        },
    );
    packet_map.insert("isGroup".to_owned(), Value::Bool(plan.is_group));

    let packet = Value::Object(packet_map);
    let text = render(&packet);
    Value::Object(Map::from_iter([
        ("packet".to_owned(), packet),
        ("text".to_owned(), Value::String(text)),
    ]))
}
