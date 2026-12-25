//! Explicit session ticks for the reserved2 wake-rate window. No real timers.
use crate::js::{js_to_number, js_truthy, num, num_json, safe_seq_i64};
use crate::{backlog, dispatch};
use hakimi_bm25::pending::is_directed_wake_reason;
use serde_json::{json, Value};

fn direct(key: &str, reason: &str) -> bool {
    key.starts_with("private:")
        || is_directed_wake_reason(reason)
        || ["quote", "bootstrap", "keyword"].iter().any(|prefix| {
            reason
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
                && reason
                    .as_bytes()
                    .get(prefix.len())
                    .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
        })
}

fn retry_delay(input: &Value, reason: &str, now: f64) -> Option<f64> {
    let st = &input["st"];
    let wake = &input["wake"];
    let mut minute = js_to_number(&wake["maxWakePerMinute"]);
    let mut hour = js_to_number(&st["wakeConfig"]["maxWakePerHour"]);
    if hour.is_nan() || hour <= 0.0 {
        hour = js_to_number(&wake["maxWakePerHour"]);
    }
    if direct(input["key"].as_str().unwrap_or_default(), reason) {
        if minute > 0.0 {
            minute = minute.max(2.0);
        }
        if hour > 0.0 {
            hour = (hour * 3.0).max(60.0);
        }
    }
    let times = st["wakeTimes"].as_array()?;
    let mut delay: f64 = 0.0;
    for (window, limit) in [(60_000.0, minute), (3_600_000.0, hour)] {
        if !limit.is_finite() || limit <= 0.0 {
            continue;
        }
        let mut count = 0;
        let mut oldest = f64::INFINITY;
        for time in times.iter().map(js_to_number).filter(|t| now - t < window) {
            count += 1;
            oldest = oldest.min(time);
        }
        if count as f64 >= limit {
            delay = delay.max(window - (now - oldest) + 500.0);
        }
    }
    (delay > 0.0).then(|| delay.round().clamp(1000.0, 60_000.0))
}

// A retry has its own deadline and must not replace a later message-merge timer.
pub(crate) fn fire(input: &mut Value) -> Value {
    let st = &input["st"];
    let retry = &st["rateLimitRetryTimer"];
    let due = num(retry.get("dueAt"));
    let now = num(input.get("now"));
    if !due.is_finite()
        || !now.is_finite()
        || now < due
        || (js_truthy(&st["pendingWakeTimer"]) && num(st.get("pendingWakeDueAt")) <= due)
    {
        return backlog::fire(input);
    }
    let retry = input["st"]["rateLimitRetryTimer"].take();
    let Some(reason) = retry["reason"].as_str() else {
        return dispatch::empty("ignored");
    };
    let seq = safe_seq_i64(retry.get("seq")).unwrap_or_default();
    if !backlog::relevant(input, reason, seq) {
        return dispatch::empty("ignored");
    }
    json!({"action":"ready","reason":reason,"seq":seq,"dueAt":null})
}

pub(crate) fn admit(input: &mut Value, dispatch: &mut Value) {
    if dispatch["action"] != "ready" {
        return;
    }
    let reason = dispatch["reason"].as_str().unwrap_or_default();
    let seq = safe_seq_i64(dispatch.get("seq")).unwrap_or_default();
    let now = num(input.get("now"));
    if js_truthy(&input["st"]["pendingWakeTimer"]) || dispatch::busy(&input["busy"], now) {
        backlog::remember(&mut input["st"], reason, seq);
        dispatch["action"] = "queued".into();
        return;
    }
    let Some(wait) = retry_delay(input, reason, now) else {
        return;
    };
    if reason.starts_with("speakerProb:") || reason.starts_with("speakerRelated:") {
        *dispatch = dispatch::empty("ignored");
        return;
    }
    let retry = &mut input["st"]["rateLimitRetryTimer"];
    if !retry.is_object() {
        *retry = json!({"reason":reason,"seq":seq,"dueAt":num_json(now + wait)});
    }
    *dispatch = json!({"action":"retry","reason":retry["reason"],"seq":retry["seq"],"dueAt":retry["dueAt"]});
}

// Consume a revalidated readyWake exactly once, immediately before the snapshot.
pub(crate) fn finish(input: &mut Value, reason: &str) {
    let now = input["now"].clone();
    let failed = input["delivered"] == false;
    let st = &mut input["st"];
    for key in [
        "rateLimitRetryTimer",
        "replyCheckTimer",
        "sleepTimer",
        "probabilitySpeaker",
    ] {
        st[key] = Value::Null;
    }
    for key in [
        "preSleepWaitSatisfiedAt",
        "preSleepWaitObservedAt",
        "preSleepWaitAccumMs",
    ] {
        st[key] = 0.into();
    }
    if !st["wakeTimes"].is_array() {
        st["wakeTimes"] = json!([]);
    }
    if let Some(times) = st["wakeTimes"].as_array_mut() {
        times.push(now.clone());
        times.drain(..times.len().saturating_sub(200));
        // Roll back only this occurrence, even if an earlier wake has the same clock.
        if failed {
            times.pop();
        }
    }
    st["lastWakeReason"] = reason.into();
    let wc = &mut st["wakeConfig"];
    if !wc.is_object() {
        *wc = json!({});
    }
    if failed
        && !js_truthy(&wc["infinite"])
        && crate::wake_config::sleep_ms(&wc["sleepUntil"]).is_some()
    {
        // Restoring a legacy finite sleep invokes setupSleepTimerV2 (infinite only).
        wc["infinite"] = true.into();
    }
    wc["sleepUntil"] = Value::Null;
    wc["lastWakeAt"] = now;
    let count = js_to_number(&wc["wakeCount"]);
    wc["wakeCount"] = num_json(if count.is_nan() { 1.0 } else { count + 1.0 });
}
