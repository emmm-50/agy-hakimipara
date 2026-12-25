//! Agent branch of /api/socialV2/wake-config and its pre-sleep observation.
use crate::js::{js_to_string, js_trim, js_truthy, num, num_json};
use crate::wake_config;
use serde_json::{json, Value};

fn keywords(raw: &Value) -> Result<Vec<String>, &'static str> {
    let words: Vec<String> = match raw {
        Value::String(s) => s
            .split(|c: char| {
                matches!(c, ',' | '，' | '、' | '\u{feff}') || (c != '\u{85}' && c.is_whitespace())
            })
            .map(str::to_owned)
            .collect(),
        Value::Array(a) if a.iter().all(|x| x.is_string() || x.is_number()) => {
            a.iter().map(js_to_string).collect()
        }
        _ => return Err("invalid_keywords"),
    };
    Ok(words
        .iter()
        .map(|word| js_trim(word))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

fn normalize(raw: &Value) -> Result<Value, &'static str> {
    let Some(cfg) = raw.as_object() else {
        return Err("invalid_config");
    };
    if cfg.keys().any(|k| {
        !matches!(
            k.as_str(),
            "mode"
                | "infinite"
                | "sleepUntil"
                | "sleepMs"
                | "triggers"
                | "batchWindowMs"
                | "maxWakePerHour"
        )
    }) {
        return Err("unknown_config_field");
    }
    let Some(raw) = cfg.get("triggers") else {
        return Ok(json!({}));
    };
    let Some(triggers) = raw.as_object() else {
        return Err("invalid_triggers");
    };
    let mut out = json!({});
    for (name, value) in triggers {
        let key = match name.as_str() {
            "at" => "atMention",
            "name" => "nameMention",
            "keyword" => "keywords",
            "prob" => "probability",
            k @ ("atMention" | "nameMention" | "question" | "poke" | "anyMessage"
            | "speakerIds" | "keywords" | "probability") => k,
            _ => return Err("unknown_trigger"),
        };
        let v = if key == "keywords" {
            Value::from(keywords(value)?)
        } else {
            value.clone()
        };
        if out.get(key).is_some_and(|prior| *prior != v) {
            return Err("conflicting_alias");
        }
        out[key] = v;
    }
    Ok(out)
}

pub(crate) fn update(
    next: &mut Value,
    cfg: &Value,
    wake: &Value,
    private: bool,
    now: i64,
) -> Result<(), &'static str> {
    let supplied = normalize(cfg)?;
    if let Some(mode) = cfg.get("mode") {
        next["mode"] = match js_trim(mode.as_str().unwrap_or(""))
            .to_ascii_lowercase()
            .as_str()
        {
            "diving" | "silent" | "quiet" | "sleep" | "normal" | "潜水" | "安静" | "正常" => {
                "diving"
            }
            "active" | "chat" | "talking" | "活跃" => "active",
            _ => return Err("invalid_mode"),
        }
        .into();
    }
    let current = next["triggers"].take();
    let mut tr = json!({});
    for name in ["atMention", "nameMention", "question", "poke", "anyMessage"] {
        tr[name] = (supplied.get(name).unwrap_or(&current[name]) == true).into();
    }
    let words = supplied.get("keywords").unwrap_or(&current["keywords"]);
    tr["keywords"] = Value::Array(
        super::list(words)
            .iter()
            .take(50)
            .map(|w| {
                let units: Vec<_> = js_to_string(w).encode_utf16().take(100).collect();
                Value::String(String::from_utf16_lossy(&units))
            })
            .collect(),
    );
    tr["speakerIds"] = if private {
        json!([])
    } else {
        wake_config::speaker_ids(supplied.get("speakerIds").unwrap_or(&current["speakerIds"]))
            .into()
    };
    let mut probability = num(supplied
        .get("probability")
        .or_else(|| current.get("probability")))
    .max(0.)
    .min(1.);
    if next["mode"] == "active" {
        tr["anyMessage"] = true.into();
    } else if next["mode"] == "diving" && supplied.get("anyMessage").is_none() {
        tr["anyMessage"] = false.into();
    }
    if !private && wake["lockAgentWakeOverride"] != false {
        next["mode"] = "diving".into();
        tr["anyMessage"] = false.into();
        let current_prob = num(current.get("probability")).max(0.).min(1.);
        let recommended = if wake["recommendedProbability"].is_null() {
            0.05
        } else {
            num(wake.get("recommendedProbability")).max(0.).min(1.)
        };
        let cap = if next["confirmedBy"] == "set_wake_config_admin" {
            current_prob
        } else {
            current_prob.max(recommended)
        };
        probability = probability.min(cap);
    }
    tr["probability"] = num_json(probability);
    next["triggers"] = tr;
    next["infinite"] = true.into();
    next["sleepUntil"] = Value::Null;
    let batch = num(cfg.get("batchWindowMs"));
    let batch = if batch.is_finite() && batch >= 1000. {
        batch
    } else {
        num(wake.get("batchWindowMs"))
    };
    if batch >= 1000. {
        next["batchWindowMs"] = num_json(batch.round().min(3_600_000.));
    }
    let max = num(next.get("maxWakePerHour"));
    if max > 0. {
        next["maxWakePerHour"] = num_json(max.round().min(200.));
    }
    if wake_config::safety(next, now)["guaranteed"] != true {
        if cfg["infinite"] == false {
            next["triggers"]["atMention"] = true.into();
        } else {
            return Err("no_wake_trigger");
        }
    }
    Ok(())
}

pub(crate) fn wait_error(st: &Value, next: &Value, wake: &Value, now: i64) -> Option<Value> {
    if wake["preSleepWaitEnabled"] == false
        || next["mode"] == "active"
        || js_truthy(&next["triggers"]["anyMessage"])
    {
        return None;
    }
    let last = super::list(&st["recentMessages"])
        .iter()
        .rev()
        .find(|m| js_truthy(m) && !js_truthy(&m["isSelf"]));
    if let Some(msg) = last {
        let text = ["tail", "plain", "text"]
            .iter()
            .map(|&k| &msg[k])
            .find(|v| js_truthy(v))
            .map(js_to_string)
            .unwrap_or_default();
        if [
            "不聊了",
            "不说了",
            "晚安",
            "睡了",
            "下了",
            "散了吧",
            "拜拜",
            "再见",
            "走了",
            "先走",
            "撤了",
            "去忙",
            "忙了",
            "下次再聊",
            "下次聊",
            "结束",
            "就到这",
            "先这样",
            "就这样吧",
            "886",
            "88",
            "睡觉了",
            "下班了",
            "去洗澡",
            "去吃饭了",
        ]
        .iter()
        .any(|s| text.contains(s))
        {
            return None;
        }
    }
    let raw = num(wake.get("preSleepWaitMs"));
    let wait = if raw.is_nan() || raw == 0. {
        300_000.
    } else {
        raw.max(0.)
    };
    let incoming = js_truthy(&st["lastIncomingAt"]);
    let since = num(st.get("lastIncomingAt"));
    let elapsed = if incoming { now as f64 - since } else { 0. };
    if (incoming && elapsed >= wait)
        || ["preSleepWaitSatisfiedAt", "preSleepWaitObservedAt"]
            .iter()
            .any(|&k| js_truthy(&st[k]) && (!incoming || since <= num(st.get(k))))
    {
        return None;
    }
    Some(
        json!({"ok":false,"error":"pre_sleep_wait_required","preSleepWaitMs":num_json(wait),"preSleepWaitRemainingMs":num_json((wait-elapsed).max(0.))}),
    )
}
