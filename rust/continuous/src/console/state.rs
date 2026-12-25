use crate::{
    incoming,
    js::{num, num_json},
    session_store, session_tools, wake_config,
};
use serde_json::{json, Value};

fn fail(code: &str) -> Value {
    json!({"ok":false,"error":code})
}

fn state(input: &Value, now: i64) -> Value {
    let st = &input["st"];
    let key = &input["key"];
    let config = session_store::wake_config(
        &st["wakeConfig"],
        key.as_str().is_some_and(|s| s.starts_with("private:")),
    );
    let count = |k: &str| st[k].as_array().map_or(0, Vec::len);
    json!({"ok":true,"key":key,"wakeSafety":wake_config::safety(&config,now),"wakeConfig":config,
        "unreadCount":count("unread"),"recentCount":count("recentMessages"),
        "lastWakeReason":st["lastWakeReason"].as_str().unwrap_or(""),
        "lastAiReplyAt":st["lastAiReplyAt"].as_i64().unwrap_or(0)})
}

fn limits(wake: &Value) -> Value {
    json!({"maxWakePerMinute":num_json(num(wake.get("maxWakePerMinute")).max(0.)),
           "maxWakePerHour":num_json(num(wake.get("maxWakePerHour")).max(0.)),
           "recommendedProbability":wake["recommendedProbability"].as_f64().unwrap_or(0.05),
           "lockAgentWakeOverride":wake["lockAgentWakeOverride"]!=false})
}

fn configure(input: &mut Value, now: i64) -> Value {
    let cfg = &input["config"];
    if cfg
        .get("mode")
        .is_some_and(|m| m != "diving" && m != "active")
    {
        return fail("invalid_mode");
    }
    let private = input["key"]
        .as_str()
        .is_some_and(|s| s.starts_with("private:"));
    let mut next = session_store::wake_config(&input["st"]["wakeConfig"], private);
    // Only the console has the administrator branch of the original route.
    let mut wake = input["wake"].clone();
    if !wake.is_object() {
        wake = json!({});
    }
    wake["lockAgentWakeOverride"] = false.into();
    if let Err(code) = session_tools::config::update(&mut next, cfg, &wake, private, now) {
        return fail(code);
    }
    if let Some(err) = session_tools::wait_error(&input["st"], &next, &wake, now) {
        return err;
    }
    if cfg.get("maxWakePerHour").is_some() {
        let cap = num(cfg.get("maxWakePerHour"));
        if !cap.is_finite() {
            return fail("invalid_wake_limit");
        }
        next["maxWakePerHour"] = if cap <= 0. {
            0
        } else {
            cap.round().clamp(1., 200.) as i64
        }
        .into();
    }
    next["confirmedBy"] = "set_wake_config_admin".into();
    next["confirmedAt"] = now.into();
    input["st"]["wakeConfig"] = next;
    state(input, now)
}

fn run(input: &mut Value, now: i64) -> Value {
    if input["op"] == "socialState" {
        return state(input, now);
    }
    if input["op"] != "consoleView" || input["canUseConsole"] != true {
        return fail("console_denied");
    }
    let exists = input["sessionExists"] == true;
    let st = &input["st"];
    let key = &input["key"];
    match input["consoleView"].as_str().unwrap_or_default() {
        "/api/status" => {
            json!({"ok":true,"mode":"reserved2","backend":"rust-offline","dshReady":false,
            "dshConnected":false,"socialV2Paused":input["paused"]==true,"role":input["roleState"]["role"].as_str(),
            "roleMode":input["roleState"]["mode"].as_str().unwrap_or("active")})
        }
        "/api/socialV2/activity" => json!({"ok":true,"paused":input["paused"]==true}),
        "/api/socialV2/config" => {
            let mut wake = limits(&input["wake"]);
            let key = key.as_str().unwrap_or_default();
            wake["sessionHintOverrides"] = json!({});
            for field in super::settings::HINTS {
                wake[field] = (input["wake"][field] != false).into();
                if let Some(v) = input["wake"]["sessionHintOverrides"][key][field].as_bool() {
                    wake["sessionHintOverrides"][key][field] = v.into();
                }
            }
            json!({"ok":true,"config":{"wake":wake},"partial":true})
        }
        "/api/sessions" => super::control::sessions(input),
        "/api/context-guard/compact" => super::control::compact(input),
        "/api/session/reset" => super::control::reset(input),
        "/api/socialV2/state" => state(input, now),
        "/api/socialV2/states" => {
            let mut rows = vec![];
            if exists {
                let mut row = state(input, now);
                let count = |ms: i64| {
                    st["wakeTimes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .filter(|t| *t > now.saturating_sub(ms))
                        .count()
                };
                row["wakesLastMinute"] = count(60_000).into();
                row["wakesLastHour"] = count(3_600_000).into();
                row["noActionCount"] = st["wakeConfig"]["noActionCount"]
                    .as_u64()
                    .unwrap_or(0)
                    .into();
                row["mutedUntil"] = st["mutedUntil"]
                    .as_i64()
                    .filter(|t| *t > now)
                    .unwrap_or(0)
                    .into();
                row["postMuteWaitExplicitAt"] = (st["postMuteWaitExplicitAt"] == true).into();
                rows.push(row);
            }
            json!({"ok":true,"conversations":rows,"limits":limits(&input["wake"])})
        }
        "/api/socialV2/wake-config" => configure(input, now),
        "/api/socialV2/wake-quota-reset" => {
            if !exists {
                return fail("not_found");
            }
            input["st"]["wakeTimes"] = json!([]);
            input["st"]["rateLimitRetryTimer"] = Value::Null;
            json!({"ok":true,"key":input["key"]})
        }
        "/api/socialV2/wake" => {
            if incoming::paused(input)
                || st["notInGroup"] == true
                || st["readyWake"].is_object()
                || input.get("reason").is_some_and(|r| r != "admin")
            {
                return fail("wake_denied");
            }
            let first = st["bootstrapSent"] != true;
            let reason = if first { "bootstrap" } else { "admin" };
            input["st"]["pendingWakeTimer"] = Value::Null;
            input["st"]["bootstrapSent"] = true.into();
            input["st"]["readyWake"] = json!({"key":input["key"],"reason":reason,"seq":0});
            json!({"ok":true,"key":input["key"],"firstWake":first,"reason":reason,"requestedReason":"admin","queued":true})
        }
        _ => fail("unsupported_console_route"),
    }
}

pub(crate) fn view(input: &mut Value) -> (Value, Vec<(char, u16)>) {
    if input["op"] == "getPrompt" {
        return model_prompt(input);
    }
    if input["op"] == "consoleView" && input["canUseConsole"] == true {
        match input["consoleView"].as_str() {
            Some("/api/socialV2/memory") => return crate::memory_tools::run("getMemory", input),
            Some("/api/socialV2/memory-update") => {
                return crate::memory_tools::run("updateMemory", input)
            }
            Some("/api/socialV2/memory-remove") => {
                return crate::memory_tools::run("removeMemory", input)
            }
            Some("/api/socialV2/memory-append") => return crate::session_memory::append(input),
            _ => {}
        }
    }
    (
        run(input, input["now"].as_i64().unwrap_or_default()),
        vec![],
    )
}

// Only the selected role excerpt, wake data and formatted current-scope
// memory. Neither host settings nor operator bootstrap notes are model data.
fn model_prompt(input: &mut Value) -> (Value, Vec<(char, u16)>) {
    let section = input["section"].as_str().unwrap_or("all").to_owned();
    let config = matches!(section.as_str(), "all" | "config");
    let memory = matches!(section.as_str(), "all" | "memory");
    if input["canReadPrompt"] != true
        || config && input["canReadStatus"] != true
        || memory && input["canReadMemory"] != true
    {
        return (fail("tool_denied"), vec![]);
    }
    let mut result = json!({"ok":true,"section":section,"key":input["key"],"partial":true});
    if matches!(section.as_str(), "role" | "all") {
        let pick = crate::role::pick(input, true).unwrap_or_default();
        result["role"] = json!({"name":input["sessionRole"].as_str(),"hint":pick["text"].as_str().unwrap_or("")});
    }
    if config {
        let view = state(input, input["now"].as_i64().unwrap_or_default());
        result["currentWakeConfig"] = view["wakeConfig"].clone();
        for k in ["wakeSafety", "unreadCount", "recentCount"] {
            result[k] = view[k].clone();
        }
    }
    if memory {
        let (m, cuts) = crate::memory_tools::run("getMemory", input);
        if m["ok"] != true {
            return (m, cuts);
        }
        result["memory"] = m["formatted"].clone();
        return (result, cuts);
    }
    (result, vec![])
}
