//! Reserved2 model tools. The session owner binds the active turn and
//! intersects its original permissions with those of this request.
pub(crate) mod config;
use crate::js::{js_truthy, num, raw_number, safe_seq_i64, JsKey};
use crate::{view, wake_config};
pub(crate) use config::wait_error;
use hakimi_bm25::receipt::{self, ModelMessagesInput};
use serde_json::{json, Value};
use std::collections::HashSet;

fn permission(op: &str) -> Option<&'static str> {
    Some(match op {
        "getUnread" => "canReadUnread",
        "getRecent" => "canReadRecent",
        "markRead" => "canMarkRead",
        "setWakeConfig" => "canSetWakeConfig",
        "getActiveMembers" => "canReadActiveMembers",
        "getPrompt" => "canReadPrompt",
        "socialState" => "canReadStatus",
        "getMemory" => "canReadMemory",
        "updateMemory" => "canUpdateMemory",
        "removeMemory" | "clearMemory" => "canRemoveMemory",
        "adjustAffection" => "canAdjustAffection",
        "appendMemory" => "canAppendMemory",
        _ => return None,
    })
}

pub(crate) fn handles(op: &str) -> bool {
    matches!(
        op,
        "sendMessage"
            | "sendSticker"
            | "sendPoke"
            | "reactEmoji"
            | "recallMessage"
            | "confirmSend"
            | "waitForMessages"
            | "getMyRecent"
            | "getMessageDetail"
    ) || permission(op).is_some()
        || crate::media::permission(op).is_some()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn seqs(items: &[Value]) -> Vec<f64> {
    items.iter().map(|m| raw_number(m.get("seq"))).collect()
}
fn numbers(items: &Value) -> Vec<f64> {
    list(items).iter().map(|v| raw_number(Some(v))).collect()
}
fn id(value: &Value) -> Option<JsKey> {
    if js_truthy(value) {
        JsKey::from_value(value)
    } else {
        None
    }
}

pub(crate) fn note(st: &mut Value, messages: &[Value]) -> i64 {
    let recent = list(&st["recentMessages"]);
    let refs: HashSet<_> = messages
        .iter()
        .filter_map(|m| id(&m["replyToMessageId"]))
        .collect();
    let quoted: Vec<_> = recent
        .iter()
        .filter(|m| !refs.is_empty() && id(&m["messageId"]).is_some_and(|i| refs.contains(&i)))
        .map(|m| raw_number(m.get("seq")))
        .collect();
    let noted = receipt::note_model_messages(ModelMessagesInput {
        recent_seqs: &seqs(recent),
        shown_context_seqs: &numbers(&st["shownContextSeqs"]),
        message_seqs: &seqs(messages),
        quoted_recent_seqs: &quoted,
        unread_seqs: &seqs(list(&st["unread"])),
        model_seen_seqs: &numbers(&st["modelSeenSeqs"]),
        last_unread_seq: raw_number(st.get("lastUnreadSeq")),
        last_read_through_seq: raw_number(st.get("lastReadThroughSeq")),
    });
    st["shownContextSeqs"] = noted.shown_context_seqs.into();
    st["modelSeenSeqs"] = noted.model_seen_seqs.into();
    noted.read_through_seq
}

fn fail(error: &str) -> Value {
    json!({"ok":false,"error":error})
}

fn read(input: &mut Value, unread: bool) -> Value {
    let raw = num(input.get("limit"));
    let limit = if raw.is_nan() || raw == 0. {
        if unread {
            30.
        } else {
            20.
        }
    } else {
        raw.clamp(1., 100.)
    };
    let now = num(input.get("now")) as i64;
    let st = &input["st"];
    let buffered = list(&st["unread"]);
    let mut output = json!({"ok":true,"key":input["key"]});
    let messages: Vec<_> = if unread {
        output["unreadCount"] = buffered.len().into();
        if let Some(after) = input.get("afterSeq") {
            let Some(cursor) = safe_seq_i64(Some(after)).filter(|n| *n >= 0) else {
                return fail("invalid_after_seq");
            };
            buffered
                .iter()
                .filter(|m| safe_seq_i64(m.get("seq")).is_some_and(|n| n > cursor))
                .take(limit as usize)
                .map(|m| view::compact(m, now))
                .collect()
        } else {
            buffered[buffered.len().saturating_sub(limit as usize)..]
                .iter()
                .map(|m| view::compact(m, now))
                .collect()
        }
    } else {
        let recent = visible_recent(st, input["canReadUnread"] == true);
        let end = (recent.len() as f64 - num(input.get("offset")).max(0.)).max(0.);
        recent[(end - limit).max(0.) as usize..end as usize]
            .iter()
            .map(|m| view::compact(m, now))
            .collect()
    };
    output["readThroughSeq"] = note(&mut input["st"], &messages).into();
    output["messages"] = messages.into();
    output
}

fn close(input: &mut Value, mark: bool) -> Value {
    let st = &input["st"];
    let last = raw_number(st.get("lastUnreadSeq"));
    let through = raw_number(st.get("lastReadThroughSeq"));
    let unread = seqs(list(&st["unread"]));
    let seen = numbers(&st["modelSeenSeqs"]);
    let watermark = receipt::read_through_seq(&seen, &[], &unread, last, through);
    let bound = safe_seq_i64(input.get("frozenThroughSeq"))
        .unwrap_or(watermark)
        .min(watermark);
    // Legacy clear-all is opt-in at both turn creation and this operation.
    let cursor = if let Some(value) = input.get("throughSeq") {
        let Some(n) =
            safe_seq_i64(Some(value)).filter(|n| *n >= 0 && *n <= bound && (*n as f64) <= last)
        else {
            return fail("invalid_through_seq");
        };
        Some(n)
    } else if mark && input["allowLegacyMarkAll"] != true {
        Some(bound)
    } else {
        None
    };
    let key = input["key"].as_str().unwrap_or_default().to_owned();
    let now = num(input.get("now")) as i64;
    let wake = &input["wake"];
    let mut next = if st["wakeConfig"].is_object() {
        st["wakeConfig"].clone()
    } else {
        wake_config::default_config(wake)
    };
    if !mark {
        if let Err(error) = config::update(
            &mut next,
            &input["config"],
            wake,
            key.starts_with("private:"),
            now,
        ) {
            return fail(error);
        }
    }
    if let Some(error) = config::wait_error(st, &next, wake, now) {
        return error;
    }
    let acknowledge = mark || (cursor.is_some() && input["canMarkRead"] == true);
    let mut state = input["st"].take();
    let st = &mut state;
    let mut marked = 0;
    if acknowledge {
        let ack = receipt::acknowledge_messages(&unread, cursor.map(|n| n as f64), last, through);
        if let Some(items) = st["unread"].as_array_mut() {
            let mut keep = ack.keep_indices.into_iter().peekable();
            let mut index = 0;
            items.retain(|_| {
                let retain = keep.next_if_eq(&index).is_some();
                index += 1;
                retain
            });
        }
        marked = ack.removed_count;
        st["lastReadThroughSeq"] = ack.last_read_through_seq.into();
    }
    st["lastActionAt"] = now.into();
    next["noActionCount"] = 0.into();
    if mark {
        if !js_truthy(&next["infinite"]) && !js_truthy(&next["sleepUntil"]) {
            next["infinite"] = true.into();
        }
        st["wakeConfig"] = next;
        wake_config::ensure(st, &input["wake"], &key, now);
    } else {
        for field in ["lastWakeAt", "wakeCount"] {
            if !js_truthy(&next[field]) {
                next[field] = 0.into();
            }
        }
        st["wakeConfig"] = next;
        for field in [
            "preSleepWaitSatisfiedAt",
            "preSleepWaitObservedAt",
            "preSleepWaitAccumMs",
        ] {
            st[field] = 0.into();
        }
        for field in ["pendingWakeTimer", "sleepTimer"] {
            if js_truthy(&st[field]) {
                st[field] = Value::Null;
            }
        }
    }
    if js_truthy(&st["replyCheckTimer"]) {
        st["replyCheckTimer"] = Value::Null;
    }
    st["wakeConfig"]["confirmedAt"] = now.into();
    st["wakeConfig"]["confirmedBy"] = if mark { "mark_read" } else { "set_wake_config" }.into();
    let read = if acknowledge {
        note(st, &[])
    } else {
        watermark
    };
    let mut out = json!({"ok":true,"key":key,"markedCount":marked,"unreadCount":list(&st["unread"]).len(),"readThroughSeq":read});
    if !mark {
        out["wakeConfig"] = st["wakeConfig"].clone();
        out["wakeSafety"] = wake_config::safety(&st["wakeConfig"], now);
    }
    input["st"] = state;
    out
}

pub(crate) fn process(input: &mut Value) -> Value {
    let op = input["op"].as_str().unwrap_or_default();
    let Some(flag) = permission(op) else {
        return fail("invalid_operation");
    };
    if input[flag] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || js_truthy(&input["paused"])
    {
        return fail("tool_denied");
    }
    match op {
        "getUnread" => read(input, true),
        "getRecent" => read(input, false),
        "markRead" => close(input, true),
        "setWakeConfig" => close(input, false),
        _ => fail("invalid_operation"),
    }
}

// Unread and recent are overlapping buffers. A quoted excerpt can also be
// embedded in text or media, so exclude the entire reference when restricted.
pub(crate) fn visible_recent(st: &Value, allow_unread: bool) -> Vec<&Value> {
    let unread = list(&st["unread"]);
    let recent = list(&st["recentMessages"]);
    if allow_unread || unread.is_empty() {
        return recent.iter().collect();
    }
    let seqs: HashSet<_> = unread
        .iter()
        .filter_map(|m| safe_seq_i64(m.get("seq")))
        .collect();
    let mid = |v: &Value| {
        v.as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| v.as_number().map(|v| v.to_string()))
    };
    let ids: HashSet<_> = unread.iter().filter_map(|m| mid(&m["messageId"])).collect();
    recent
        .iter()
        .filter(|m| {
            !safe_seq_i64(m.get("seq")).is_some_and(|seq| seqs.contains(&seq))
                && !["messageId", "replyToMessageId"]
                    .iter()
                    .any(|&k| mid(&m[k]).is_some_and(|id| ids.contains(&id)))
        })
        .collect()
}
