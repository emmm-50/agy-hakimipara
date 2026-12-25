//! In-memory busy queue and explicit timer ticks. No wall clock or timer handles.
use crate::js::{js_truthy, raw_number, safe_seq_i64};
use crate::{dispatch, speaker};
use hakimi_bm25::pending::{
    is_timer_wake_reason, plan_remember_pending_wake, select_highest_pending_wake, PendingWake,
};
use serde_json::{json, Value};

pub(crate) fn relevant(input: &Value, reason: &str, seq: i64) -> bool {
    if is_timer_wake_reason(reason) {
        return true;
    }
    let st = &input["st"];
    let unread = st["unread"].as_array().map_or(&[][..], Vec::as_slice);
    let source = if seq == 0 {
        unread.last()
    } else {
        unread
            .iter()
            .find(|m| safe_seq_i64(m.get("seq")) == Some(seq))
    };
    let Some(source) = source.filter(|m| js_truthy(m)) else {
        return reason == "poke" && seq == 0;
    };
    let related = reason.starts_with("speakerRelated:");
    let id = if related {
        &source["relatedSpeaker"]["id"]
    } else if reason.starts_with("speakerProb:") {
        &source["userId"]
    } else {
        return true;
    };
    let Some(id) = id.as_str() else { return false };
    speaker::configured_speaker_probability(input.get("wake"), id)
        .and_then(|base| speaker::resolve_policy(input, st, id, related, base, source.get("seq")))
        .is_some()
}

fn candidate(reason: &str, seq: i64) -> PendingWake {
    PendingWake {
        reason: reason.to_owned(),
        key: format!("{seq}:{reason}"),
    }
}

pub(crate) fn remember(st: &mut Value, reason: &str, seq: i64) {
    if st["pendingWakeReasons"].is_null() {
        st["pendingWakeReasons"] = json!([]);
    }
    let Some(queue) = st["pendingWakeReasons"].as_array_mut() else {
        return;
    };
    let existing: Vec<_> = queue
        .iter()
        .map(|item| {
            candidate(
                item["reason"].as_str().unwrap_or_default(),
                safe_seq_i64(item.get("seq")).unwrap_or_default(),
            )
        })
        .collect();
    let plan = plan_remember_pending_wake(&existing, &candidate(reason, seq));
    if plan.appended {
        queue.push(json!({"reason":reason,"seq":seq}));
        if let Some(index) = plan.drop_index {
            queue.remove(index);
        }
    }
}

fn next(st: &mut Value) -> Option<Value> {
    let queue = st.get_mut("pendingWakeReasons")?.as_array_mut()?;
    let reasons: Vec<_> = queue
        .iter()
        .map(|item| item["reason"].as_str().unwrap_or_default())
        .collect();
    let index = select_highest_pending_wake(&reasons)?;
    Some(queue.remove(index))
}

pub(crate) fn resume(input: &mut Value) -> Value {
    while let Some(item) = input.get_mut("st").and_then(next) {
        let Some(reason) = item["reason"].as_str() else {
            continue;
        };
        let seq = safe_seq_i64(item.get("seq")).unwrap_or_default();
        if !relevant(input, reason, seq) {
            continue;
        }
        if matches!(reason, "timeout" | "replyCheck" | "proactiveCheck") {
            return json!({"action":reason,"reason":reason,"seq":seq,"dueAt":null});
        }
        input["triggerSeq"] = seq.into();
        input["replayed"] = true.into();
        return dispatch::schedule(input, Some(reason), seq);
    }
    dispatch::empty("idle")
}

pub(crate) fn fire(input: &mut Value) -> Value {
    let now = raw_number(input.get("now"));
    let Some(st) = input.get_mut("st") else {
        return dispatch::empty("idle");
    };
    let due = raw_number(st.get("pendingWakeDueAt"));
    if !js_truthy(&st["pendingWakeTimer"]) || !now.is_finite() || !due.is_finite() || due > now {
        return dispatch::empty("idle");
    }
    let reason = st["pendingWakeReason"].take();
    let seq = safe_seq_i64(st.get("pendingWakeSeq")).unwrap_or_default();
    st["pendingWakeTimer"] = false.into();
    for field in [
        "pendingWakeFirstAt",
        "pendingWakeDueAt",
        "pendingWakeDeadlineAt",
        "pendingWakeSeq",
    ] {
        st[field] = 0.into();
    }
    st["speakerWakeBatch"] = Value::Null;
    if reason
        .as_str()
        .is_some_and(|s| !s.is_empty() && relevant(input, s, seq))
    {
        json!({"action":"ready","reason":reason,"seq":seq,"dueAt":null})
    } else {
        resume(input)
    }
}
