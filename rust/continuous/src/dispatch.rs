//! In-memory scheduleWakeV2 transitions. No wall clock or timer handles.
use crate::js::{js_trim, js_truthy, num, num_json, safe_seq_i64};
use crate::{backlog, delay};
use hakimi_bm25::pending::{is_timer_wake_reason, wake_priority};
use hakimi_bm25::schedule::{plan_pending_wake, PendingWakeInput};
use hakimi_bm25::wake::{
    compute_message_merge_delay, should_apply_message_merge, MessageMergeDelayInput,
};
use serde_json::{json, Value};

pub(crate) fn empty(action: &str) -> Value {
    json!({"action":action, "reason":null, "seq":null, "dueAt":null})
}

fn pending(st: &Value, action: &str) -> Value {
    json!({"action":action, "reason":st["pendingWakeReason"],
           "seq":st["pendingWakeSeq"], "dueAt":st["pendingWakeDueAt"]})
}

pub(crate) fn busy(signals: &Value, now: f64) -> bool {
    let started = num(signals.get("turnStartedAt"));
    js_truthy(&signals["pendingWake"])
        || js_truthy(&signals["promptRunning"])
        || num(signals.get("promptQueued")) > 0.
        || (started.is_finite() && started > 0. && now - started < 15. * 60_000.)
}

fn arm(st: &mut Value, due: f64) {
    st["pendingWakeDueAt"] = num_json(due);
    st["pendingWakeTimer"] = true.into();
}

fn extend(input: &mut Value, now: f64) -> bool {
    let st = &input["st"];
    if !js_truthy(&st["pendingWakeTimer"])
        || !js_truthy(&st["pendingWakeFirstAt"])
        || js_truthy(&st["pendingWakeDeadlineAt"])
    {
        return false;
    }
    let merge = delay::merge_config(&input["wake"]);
    let current = st["pendingWakeReason"].as_str().unwrap_or_default();
    if !merge.enabled || !should_apply_message_merge(js_trim(current)) {
        return false;
    }
    let plan = compute_message_merge_delay(MessageMergeDelayInput {
        now_ms: now,
        first_message_at: num(st.get("pendingWakeFirstAt")),
        wait_ms: merge.wait_ms,
        max_wait_ms: merge.max_wait_ms,
        deadline_at: f64::INFINITY,
    });
    if plan.reset {
        arm(&mut input["st"], now + plan.delay_ms);
    }
    plan.reset
}

fn merge_pending(input: &mut Value, reason: &str, seq: i64, now: f64) -> Value {
    let st = &input["st"];
    let timing = delay::timing(input, reason, seq);
    let plan = plan_pending_wake(&PendingWakeInput {
        seq: seq as f64,
        priority: wake_priority(reason) as f64,
        current_priority: wake_priority(st["pendingWakeReason"].as_str().unwrap_or_default())
            as f64,
        pending_seq: num(st.get("pendingWakeSeq")),
        direct: timing.direct,
        deadline_at: num(st.get("pendingWakeDeadlineAt")),
        due_at: num(st.get("pendingWakeDueAt")),
        now,
        direct_ms: timing.direct_ms,
    });
    let st = &mut input["st"];
    if plan.replace {
        st["pendingWakeReason"] = reason.into();
        st["pendingWakeSeq"] = seq.into();
    }
    // Directness belongs to the incoming candidate even when the old reason wins.
    if let Some(delay_ms) = plan.arm_delay_ms {
        st["pendingWakeDeadlineAt"] = num_json(plan.deadline_at);
        arm(st, now + delay_ms);
    } else {
        extend(input, now);
    }
    pending(&input["st"], "merged")
}

pub(crate) fn schedule(input: &mut Value, reason: Option<&str>, seq: i64) -> Value {
    if input["enabled"] == false
        || js_truthy(&input["paused"])
        || input["sessionAllowed"] == false
        || (input["key"]
            .as_str()
            .is_some_and(|s| s.starts_with("group:"))
            && js_truthy(&input["muted"]))
    {
        return empty("ignored");
    }
    let now = num(input.get("now"));
    let Some(reason) = reason else {
        return if extend(input, now) {
            pending(&input["st"], "merged")
        } else {
            empty("idle")
        };
    };
    let seq = if seq == 0 && !is_timer_wake_reason(reason) {
        safe_seq_i64(input["st"].get("lastUnreadSeq")).unwrap_or(0)
    } else {
        seq
    };
    if !backlog::relevant(input, reason, seq) {
        return empty("ignored");
    }
    if js_truthy(&input["st"]["pendingWakeTimer"]) {
        return merge_pending(input, reason, seq, now);
    }
    if input["st"]["readyWake"].is_object() || busy(&input["busy"], now) {
        backlog::remember(&mut input["st"], reason, seq);
        return json!({"action":"queued", "reason":reason, "seq":seq, "dueAt":null});
    }
    let replayed = input["op"] == "resume" || js_truthy(&input["replayed"]);
    let plan = delay::plan_for(input, reason, seq, replayed);
    let st = &mut input["st"];
    for key in ["replyCheckTimer", "sleepTimer"] {
        if js_truthy(&st[key]) {
            st[key] = Value::Null;
        }
    }
    st["pendingWakeReason"] = reason.into();
    st["pendingWakeSeq"] = seq.into();
    st["pendingWakeFirstAt"] = num_json(plan.first_at);
    st["pendingWakeDeadlineAt"] = num_json(plan.deadline_at);
    arm(st, now + plan.delay_ms);
    pending(st, "armed")
}
