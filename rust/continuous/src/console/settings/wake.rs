//! Console edits are a narrow overlay. The owner still supplies the policy,
//! permission switches, limits, and all other execution configuration.
use super::{Result, Settings, HINTS};
use crate::{content_guard::sensitive, js::num_json};
use serde_json::{json, Value};

fn normalize(k: &str, v: &Value) -> Result<Value> {
    const INVALID: &str = "invalid_wake_config";
    match k {
        "defaultMode" if v == "diving" || v == "active" => Ok(v.clone()),
        "recommendedKeywords" => {
            let words = v.as_array().ok_or(INVALID)?;
            if words.iter().any(|w| !w.is_string()) {
                return Err(INVALID);
            }
            let list: Vec<_> = words
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(50)
                .map(|s| s.chars().take(100).collect::<String>())
                .collect();
            if list.iter().any(|s| sensitive(s)) {
                return Err("unsafe_settings_text");
            }
            Ok(list.into())
        }
        "recommendedAtMention"
        | "recommendedNameMention"
        | "recommendedQuestion"
        | "recommendedPoke"
        | "lockAgentWakeOverride"
        | "preSleepWaitEnabled"
        | "participationHintEnabled"
        | "proactiveHintEnabled"
        | "messageMergeEnabled" => v.as_bool().map(Value::from).ok_or(INVALID),
        "recommendedProbability" => v.as_f64().map(|n| num_json(n.clamp(0., 1.))).ok_or(INVALID),
        "maxWakePerMinute"
        | "maxWakePerHour"
        | "batchWindowMs"
        | "directBatchWindowMs"
        | "noActionLimit"
        | "preSleepWaitMs"
        | "messageMergeWaitMs"
        | "messageMergeMaxWaitMs" => {
            let n = v.as_f64().ok_or(INVALID)?.round();
            let (min, max) = match k {
                "batchWindowMs" => (1000., 3600000.),
                "directBatchWindowMs" => (300., 8000.),
                "messageMergeWaitMs" => (500., 30000.),
                "messageMergeMaxWaitMs" => (1000., 60000.),
                _ => (0., 9007199254740991.),
            };
            Ok(num_json(n.clamp(min, max)))
        }
        _ => Err(INVALID),
    }
}

impl Settings {
    pub(crate) fn enabled(&self) -> bool {
        self.global["enabled"] != false
    }

    pub(super) fn apply_global(&self, input: &mut Value) {
        if let Some(overlay) = self.global["wake"].as_object() {
            for (k, v) in overlay {
                input["wake"][k] = v.clone();
            }
            if !overlay.is_empty() {
                input["refreshWakeDefaults"] = true.into();
            }
        }
        if input["op"] != "console" && !self.enabled() {
            input["enabled"] = false.into();
        }
    }

    pub(super) fn update_global(&mut self, body: &Value) -> Result<Vec<String>> {
        let Some(fields) = body.as_object() else {
            return Err("invalid_social_config");
        };
        let mut next = self.global.clone();
        let mut skipped = Vec::new();
        let mut changed = false;
        for (k, v) in fields {
            match k.as_str() {
                "enabled" if v.is_boolean() => {
                    next[k] = v.clone();
                    changed = true;
                }
                "wake" if v.is_object() => {
                    for (field, value) in v.as_object().unwrap() {
                        match field.as_str() {
                            "recommendedDefaultInfinite"
                            | "recommendedSleepMinMs"
                            | "recommendedSleepMaxMs"
                            | "sleepMinMs"
                            | "sleepMaxMs"
                            | "recommendedHint"
                            | "maxWakeConfigReminders" => {
                                skipped.push(format!("wake.{field}"));
                            }
                            _ => {
                                next["wake"][field] = normalize(field, value)?;
                                changed = true;
                            }
                        }
                    }
                }
                // saveV2Config sends a complete form. Only the supported
                // wake fields are committed, with all other sections reported.
                "agentPreset"
                | "provideRecommendations"
                | "maxConcurrentTurns"
                | "autoReplyCheckMs"
                | "tools"
                | "send"
                | "wait"
                | "proactive"
                | "sticker"
                | "context"
                | "feedback"
                | "repeatChain"
                | "longForward"
                | "groupWelcome" => skipped.push(k.clone()),
                _ => return Err("invalid_social_config"),
            }
        }
        if !changed {
            return Err("unsupported_social_config");
        }
        self.global = next;
        Ok(skipped)
    }
    pub(super) fn social_config(
        &mut self,
        input: &Value,
        method: &str,
        body: &Value,
    ) -> Result<Value> {
        let mut skipped = vec![];
        if method == "POST" {
            if input["key"] != ""
                || input["policy"]["tools"]["setWakeConfig"] == false
                || input["policy"]["socialV2"]["tools"]["setWakeConfig"] == false
            {
                return Err("console_denied");
            }
            skipped = self.update_global(body)?;
        } else if method != "GET" {
            return Err("unsupported_console_route");
        }
        let mut wake = json!({"sessionHintOverrides":{}});
        if let Some(base) = input["wake"].as_object() {
            for (k, v) in base {
                if let Ok(normal) = normalize(k, v) {
                    wake[k] = normal;
                }
            }
        }
        if let Some(patch) = self.global["wake"].as_object() {
            for (k, v) in patch {
                wake[k] = v.clone();
            }
        }
        for k in HINTS {
            if wake[k].is_null() {
                wake[k] = true.into();
            }
        }
        let key = input["key"].as_str().unwrap_or_default();
        if let Some(entry) = self.hints.get(key) {
            wake["sessionHintOverrides"][key] = entry.clone();
        }
        let enabled = self.enabled()
            && input["policy"]["enabled"] != false
            && input["policy"]["socialV2"]["enabled"] != false;
        Ok(
            json!({"ok":true,"config":{"enabled":enabled,"wake":wake},"partial":true,"unsupportedFields":skipped}),
        )
    }
}
