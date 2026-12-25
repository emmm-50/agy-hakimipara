//! Advance one caller-selected session by at most one wake. No timer handles.
use crate::js::{js_to_string, js_truthy, num, num_json, raw_number};
use crate::{backlog, dispatch, incoming, wake_config, wake_rate};
use chrono::{Local, TimeZone, Timelike};
use serde_json::{json, Value};
use std::hash::{BuildHasher, RandomState};

fn bounded(value: f64, fallback: f64, min: f64) -> f64 {
    let ms = if value.is_finite() && value != 0. {
        value
    } else {
        fallback
    };
    ms.round().clamp(min, 86_400_000.)
}

fn roll(input: &Value, field: &str) -> f64 {
    let n = raw_number(input.get(field));
    if (0.0..1.0).contains(&n) {
        n
    } else {
        (RandomState::new().hash_one(field) >> 11) as f64 / (1u64 << 53) as f64
    }
}

// Check again when firing a rate retry and consuming a previously ready wake.
pub(crate) fn allowed(input: &Value, reason: &str) -> bool {
    let reason = reason.split_once(':').map_or(reason, |(base, _)| base);
    if reason == "timeout" {
        return false;
    }
    if !matches!(reason, "replyCheck" | "proactiveCheck") {
        return true;
    }
    if input["enabled"] == false
        || input["sessionAllowed"] == false
        || input["canSendMessage"] == false
        || incoming::paused(input)
        || js_truthy(&input["st"]["notInGroup"])
    {
        return false;
    }
    let key = input["key"].as_str().unwrap_or_default();
    if reason == "replyCheck" {
        let ms = num(input.get("autoReplyCheckMs"));
        return key.starts_with("group:")
            && input["wake"]["preSleepWaitEnabled"] == true
            && (!ms.is_finite() || ms > 0.);
    }
    let p = &input["proactive"];
    if let Some(id) = key.strip_prefix("private:") {
        p["ownerPrivateEnabled"] == true && id == js_to_string(&input["ownerQQ"])
    } else {
        key.starts_with("group:") && p["enabled"] == true
    }
}

fn recent_self(st: &Value, now: f64, window: f64) -> impl Iterator<Item = &Value> {
    st["recentMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |m| {
            js_truthy(&m["isSelf"])
                && now
                    - if js_truthy(&m["time"]) {
                        num(m.get("time"))
                    } else {
                        0.
                    }
                    < window
        })
}

// Only confirmed tool sends without auto-mark-read call this. Direct turns do not.
pub(crate) fn after_turn(input: &Value, st: &mut Value) {
    if !allowed(input, "replyCheck")
        || js_truthy(&st["notInGroup"])
        || [
            "pendingWakeTimer",
            "sleepTimer",
            "replyCheckTimer",
            "readyWake",
        ]
        .iter()
        .any(|&k| js_truthy(&st[k]))
    {
        return;
    }
    let now = raw_number(input.get("now"));
    let mut delay = bounded(num(input.get("autoReplyCheckMs")), 30_000., 1000.);
    let mut count = 0;
    let mut asked = false;
    for m in recent_self(st, now, 15_000.) {
        count += 1;
        let text = if js_truthy(&m["text"]) {
            &m["text"]
        } else {
            &m["plain"]
        };
        asked |= text
            .as_str()
            .is_some_and(|s| s.contains(|c: char| "?？吗呢怎么有没有能不能".contains(c)));
    }
    if asked {
        delay = (delay * 1.5).round();
    }
    if count >= 3 {
        delay = (delay * 1.3).round();
    }
    st["replyCheckTimer"] = json!({"dueAt":num_json(now + delay.min(86_400_000.))});
}

fn proactive(input: &Value, now: f64) -> bool {
    let p = &input["proactive"];
    let st = &input["st"];
    let threshold = num(p.get("idleThresholdMs"));
    let threshold = if threshold.is_nan() || threshold == 0. {
        900_000.
    } else {
        threshold
    };
    let last = if js_truthy(&st["lastIncomingAt"]) {
        num(st.get("lastIncomingAt"))
    } else {
        0.
    };
    if !(now - last >= threshold) {
        return false;
    }
    let base = num(p.get("probability"));
    let mut prob = if base.is_finite() {
        base.clamp(0., 1.)
    } else {
        0.4
    };
    if st["pendingThoughts"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|t| js_truthy(t) && (!js_truthy(&t["expiresAt"]) || now < num(t.get("expiresAt"))))
    }) {
        prob = (prob * 1.4).min(1.);
    }
    if js_truthy(&st["lastAiReplyAt"]) && now - num(st.get("lastAiReplyAt")) < 1_800_000. {
        prob *= 0.5;
    }
    let hour = input["localHour"].as_u64().filter(|h| *h < 24).or_else(|| {
        Local
            .timestamp_millis_opt(now as i64)
            .single()
            .map(|t| t.hour() as u64)
    });
    if !matches!(hour, Some(8..=22)) {
        prob *= 0.3;
    }
    if recent_self(st, now, 3_600_000.).take(5).count() >= 5 {
        prob *= 0.3;
    }
    roll(input, "randomRoll") < prob
}

fn arm_proactive(input: &mut Value, now: f64) {
    let p = &input["proactive"];
    let min = bounded(num(p.get("checkIntervalMinMs")), 1_800_000., 60_000.);
    let max = bounded(num(p.get("checkIntervalMaxMs")), 5_400_000., min);
    let delay = (min + roll(input, "intervalRoll") * (max - min)).floor();
    input["st"]["proactiveTimer"] = json!({"dueAt":num_json(now + delay)});
}

fn due(st: &Value, name: &str) -> f64 {
    raw_number(st[name].get("dueAt"))
}

fn can_resume(input: &Value, now: f64) -> bool {
    !dispatch::busy(&input["busy"], now)
        && !js_truthy(&input["st"]["pendingWakeTimer"])
        && input["st"]["pendingWakeReasons"]
            .as_array()
            .is_some_and(|q| !q.is_empty())
}

pub(crate) fn next_due(input: &Value) -> Value {
    let st = &input["st"];
    if incoming::paused(input) || st["readyWake"].is_object() || js_truthy(&st["notInGroup"]) {
        return Value::Null;
    }
    let now = raw_number(input.get("now"));
    let mut next = if can_resume(input, now) {
        now
    } else {
        f64::INFINITY
    };
    if js_truthy(&st["pendingWakeTimer"]) {
        next = next.min(raw_number(st.get("pendingWakeDueAt")));
    }
    for name in ["rateLimitRetryTimer", "replyCheckTimer", "proactiveTimer"] {
        next = next.min(due(st, name));
    }
    num_json(next)
}

pub(crate) fn tick(input: &mut Value) -> Value {
    let now = raw_number(input.get("now"));
    if !now.is_finite() || js_truthy(&input["st"]["notInGroup"]) {
        return dispatch::empty("ignored");
    }
    let st = &mut input["st"];
    st["sleepTimer"] = Value::Null;
    if st["wakeConfig"].is_object() {
        st["wakeConfig"]["infinite"] = true.into();
        st["wakeConfig"]["sleepUntil"] = Value::Null;
    }
    if !allowed(input, "replyCheck") {
        input["st"]["replyCheckTimer"] = Value::Null;
    }
    if !allowed(input, "proactiveCheck") {
        input["st"]["proactiveTimer"] = Value::Null;
    } else if !due(&input["st"], "proactiveTimer").is_finite() {
        arm_proactive(input, now);
    }
    let mut plan = wake_rate::fire(input);
    if plan["action"] == "idle" && can_resume(input, now) {
        plan = backlog::resume(input);
    }
    // replayPendingWakeReasonsV2 re-arms reply checks, drops stale proactive
    // opportunities, and never wakes a finite sleeper.
    match plan["action"].as_str() {
        Some("replyCheck") => {
            let mut st = input["st"].take();
            after_turn(input, &mut st);
            input["st"] = st;
            return dispatch::empty("idle");
        }
        Some("timeout" | "proactiveCheck") => return dispatch::empty("ignored"),
        Some("idle") => (),
        _ => return plan,
    }
    if due(&input["st"], "replyCheckTimer") <= now {
        input["st"]["replyCheckTimer"] = Value::Null;
        return json!({"action":"ready","reason":"replyCheck","seq":0,"dueAt":null});
    }
    if due(&input["st"], "proactiveTimer") <= now {
        arm_proactive(input, now);
        let key = input["key"].as_str().unwrap_or_default().to_owned();
        let wake = input["wake"].clone();
        wake_config::ensure(&mut input["st"], &wake, &key, now as i64);
        if !js_truthy(&input["st"]["pendingWakeTimer"])
            && !dispatch::busy(&input["busy"], now)
            && proactive(input, now)
        {
            return json!({"action":"ready","reason":"proactiveCheck","seq":0,"dueAt":null});
        }
    }
    dispatch::empty("idle")
}
