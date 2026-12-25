//! Console edits are a narrow overlay. The owner still supplies the policy,
//! permission switches, limits, and all other execution configuration.
use super::{Result, Settings};
use crate::{content_guard::sensitive, js::num_json};
use serde_json::{json, Value};

pub(super) fn normalize(k: &str, v: &Value) -> Result<Value> {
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
        self.global["enabled"] != false && self.base["enabled"] != false
    }
    pub(super) fn apply_global(&self, input: &mut Value) {
        self.apply_sections(input);
        if self.global["wake"].is_object() {
            input["refreshWakeDefaults"] = true.into();
        }
        if input["op"] != "console" && !self.enabled() {
            input["enabled"] = false.into();
        }
    }

    pub(super) fn update_global(&mut self, body: &Value) -> Result<()> {
        self.global = super::social::validated(&self.base, &self.global, body)?;
        self.force_sync = body["forceSyncSessions"] == true;
        Ok(())
    }

    pub(super) fn social_config(
        &mut self,
        input: &Value,
        method: &str,
        body: &Value,
    ) -> Result<Value> {
        if method == "POST" {
            if input["key"] != ""
                || input["policy"]["tools"]["setWakeConfig"] == false
                || input["policy"]["socialV2"]["tools"]["setWakeConfig"] == false
            {
                return Err("console_denied");
            }
            self.update_global(body)?;
        } else if method != "GET" {
            return Err("unsupported_console_route");
        }
        let mut config = self.merged();
        config.as_object_mut().unwrap().remove("maxConcurrentTurns");
        config["wake"]["sessionHintOverrides"] = json!({});
        let key = input["key"].as_str().unwrap_or_default();
        if let Some(entry) = self.hints.get(key) {
            config["wake"]["sessionHintOverrides"][key] = entry.clone();
        }
        config["customPreset"] = self.preset.clone();
        Ok(json!({"ok":true,"config":config,"maxConcurrentTurns":self.limit()}))
    }
}
