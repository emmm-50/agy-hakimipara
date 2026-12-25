//! Pure reserved2 defaults and wakeability decisions. Timers are state only.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num, num_json};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde_json::{json, Value};

pub(crate) fn default_config(wake: &Value) -> Value {
    let setting = |field: &str, fallback: f64| {
        let n = num(wake.get(field));
        if n.is_nan() || n == 0. {
            fallback
        } else {
            n
        }
    };
    let active = wake["defaultMode"] == "active";
    let keywords: Vec<_> = wake["recommendedKeywords"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            if v.is_null() {
                "null".into()
            } else {
                js_to_string(v)
            }
        })
        .collect();
    json!({
        "mode":if active {"active"} else {"diving"}, "infinite":true, "sleepUntil":null,
        "triggers":{
            "atMention":wake["recommendedAtMention"] != false,
            "nameMention":wake["recommendedNameMention"] != false,
            "speakerIds":[], "keywords":keywords,
            "question":wake["recommendedQuestion"] != false,
            "poke":wake["recommendedPoke"] != false, "anyMessage":active,
            "probability":num_json(setting("recommendedProbability",0.).clamp(0.,1.))
        },
        "batchWindowMs":num_json(setting("batchWindowMs",8000.).max(1000.)),
        "directBatchWindowMs":num_json(setting("directBatchWindowMs",1500.).clamp(300.,8000.)),
        "lastWakeAt":0, "wakeCount":0, "noActionCount":0, "confirmedAt":0, "confirmedBy":"default"
    })
}

pub(crate) fn initial(wake: &Value) -> Value {
    let config = default_config(wake);
    json!({
        "wakeConfig":config, "recentMessages":[], "unread":[], "lastWakeReason":"",
        "lastAiReplyAt":0, "lastActionAt":0, "bootstrapSent":false,
        "wakeTimes":[], "sendTimes":[], "stickerCollectTimes":[],
        "pendingWakeTimer":null, "pendingWakeFirstAt":0, "sleepTimer":null,
        "replyCheckTimer":null, "proactiveTimer":null, "rateLimitRetryTimer":null,
        "lastIncomingAt":0, "preSleepWaitSatisfiedAt":0, "preSleepWaitObservedAt":0,
        "preSleepWaitAccumMs":0, "lastUnreadSeq":0, "lastReadThroughSeq":0,
        "modelSeenSeqs":[], "activeTopics":[], "pendingThoughts":[], "memberImpressions":{},
        "mutedUntil":0, "postMuteWaitExplicitAt":false
    })
}

pub(crate) fn refresh(st: &mut Value, wake: &Value) -> bool {
    let old = &st["wakeConfig"];
    if old["confirmedBy"] != "default" {
        return false;
    }
    let mut next = default_config(wake);
    for name in ["lastWakeAt", "wakeCount", "noActionCount", "confirmedAt"] {
        if js_truthy(&old[name]) {
            next[name] = old[name].clone();
        }
    }
    st["wakeConfig"] = next;
    true
}

pub(crate) fn speaker_ids(value: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    let mut push = |s: &str| {
        let s = js_trim(s);
        if !s.is_empty()
            && !s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit())
            && !ids.iter().any(|id| id == s)
        {
            ids.push(s.to_owned());
        }
        ids.len() == 20
    };
    if let Some(values) = value.as_array() {
        for v in values {
            if push(&js_to_string(v)) {
                break;
            }
        }
    } else {
        for s in js_to_string(value).split(|c: char| {
            matches!(c, ',' | '，' | '\u{feff}') || (c.is_whitespace() && c != '\u{85}')
        }) {
            if push(s) {
                break;
            }
        }
    }
    ids
}

// Legacy finite sleeps may survive in a supplied snapshot. ISO dates use
// UTC, while date-times without an offset use the caller's local timezone.
pub(crate) fn sleep_ms(value: &Value) -> Option<i64> {
    let s = js_trim(value.as_str()?);
    if let Ok(ts) = DateTime::parse_from_rfc3339(s) {
        return Some(ts.timestamp_millis());
    }
    if let Ok(day) = s.parse::<NaiveDate>() {
        return Some(day.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    let local = s.parse::<NaiveDateTime>().ok()?;
    Local
        .from_local_datetime(&local)
        .earliest()
        .map(|ts| ts.timestamp_millis())
}

pub(crate) fn safety(config: &Value, now: i64) -> Value {
    let tr = &config["triggers"];
    let hard = config["mode"] == "active"
        || ["anyMessage", "atMention", "nameMention", "question", "poke"]
            .iter()
            .any(|&k| js_truthy(&tr[k]))
        || tr["keywords"].as_array().is_some_and(|v| !v.is_empty())
        || !speaker_ids(&tr["speakerIds"]).is_empty();
    let timed = !js_truthy(&config["infinite"])
        && sleep_ms(&config["sleepUntil"]).is_some_and(|ts| ts > now);
    let soft = js_to_number(&tr["probability"]) > 0.0;
    let confirmed = num(config.get("confirmedAt"));
    let stale = !js_truthy(&config["confirmedAt"])
        || !confirmed.is_finite()
        || now as f64 - confirmed > 86_400_000.0;
    json!({"hard":hard,"timed":timed,"soft":soft,"guaranteed":hard || timed || soft,"stale":stale})
}

// True means a reset, not just cleanup of the speaker list.
pub(crate) fn ensure(st: &mut Value, wake: &Value, key: &str, now: i64) -> bool {
    if !st["wakeConfig"].is_object() {
        return false;
    }
    let tr = &mut st["wakeConfig"]["triggers"];
    if !tr.is_object() {
        *tr = json!({});
    }
    tr["speakerIds"] = speaker_ids(&tr["speakerIds"]).into();
    if safety(&st["wakeConfig"], now)["guaranteed"] == true {
        return false;
    }
    st["wakeConfig"] = default_config(wake);
    if js_truthy(&st["sleepTimer"]) {
        st["sleepTimer"] = Value::Null;
    }
    if (!key.is_empty() || js_truthy(&st["key"])) && js_truthy(&st["replyCheckTimer"]) {
        st["replyCheckTimer"] = Value::Null;
    }
    true
}
