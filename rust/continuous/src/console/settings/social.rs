//! Only fields reachable from the social-v2 form may enter the overlay.
//! A preset never captures secrets, host policy or another key's hint map.
use super::{Result, Settings};
use crate::{content_guard::sensitive, js::num_json};
use serde_json::{json, Value};

const TOOLS: &[(&str, &str)] = &[
    ("getPrompt", "canReadPrompt"),
    ("feedback", "canReportFeedback"),
    ("reminders", "canUseReminders"),
    ("getUnread", "canReadUnread"),
    ("getRecent", "canReadRecent"),
    ("socialState", "canReadStatus"),
    ("searchHistory", "canReadHistory"),
    ("markRead", "canMarkRead"),
    ("getImages", "canReadImages"),
    ("getAudio", "canReadAudio"),
    ("slangQuery", "canReadSlang"),
    ("slangSubmit", "canSubmitSlang"),
    ("getVideo", "canReadVideo"),
    ("getSelfImage", "canGetSelfImage"),
    ("sendSelfImage", "canSendSelfImage"),
    ("sendVoice", "canSendVoice"),
    ("sendWebImage", "canSendWebImage"),
    ("sendGeneratedImage", "canSendGeneratedImage"),
    ("codexGenerateImage", "canGenerateImage"),
    ("webSearch", "canSearchWeb"),
    ("webFetch", "canFetchWeb"),
    ("getForwardMsg", "canReadForward"),
    ("getActiveMembers", "canReadActiveMembers"),
    ("listStickers", "canListStickers"),
    ("getStickerImage", "canReadStickerImage"),
    ("sendSticker", "canSendSticker"),
    ("setWakeConfig", "canSetWakeConfig"),
    ("waitMessages", "canWaitMessages"),
    ("getMyRecent", "canReadMyRecent"),
    ("getMessageDetail", "canReadMessageDetail"),
    ("sendPoke", "canSendPoke"),
    ("reactEmoji", "canReactEmoji"),
    ("recallMessage", "canRecallMessage"),
    ("reply", "canUseTextAliases"),
    ("sendBurst", "canSendBurst"),
    ("sendGroup", "canSendMessage"),
    ("sendPrivate", "canSendMessage"),
    ("sendMessage", "canSendMessage"),
    ("memory", "canReadMemory"),
    ("getGroupMembers", "canReadGroupMembers"),
];
const SECTIONS: &[&str] = &[
    "wake",
    "send",
    "wait",
    "context",
    "proactive",
    "sticker",
    "feedback",
    "tools",
    "repeatChain",
    "longForward",
    "groupWelcome",
];
pub(super) fn source(k: &str) -> &str {
    if k == "sticker" {
        "stickerConfig"
    } else {
        k
    }
}
fn defaults() -> Value {
    let mut v = json!({
      "enabled":true,"directReplyEnabled":true,"provideRecommendations":true,"autoReplyCheckMs":30000,
      "maxConcurrentTurns":2,"agentPreset":"","tools":{},
      "wake":{"defaultMode":"diving","recommendedProbability":0,"recommendedKeywords":[],"recommendedAtMention":true,
        "recommendedNameMention":true,"recommendedQuestion":true,"recommendedPoke":true,"recommendedHint":"",
        "recommendedDefaultInfinite":true,"recommendedSleepMinMs":300000,"recommendedSleepMaxMs":7200000,
        "sleepMinMs":60000,"sleepMaxMs":0,"maxWakePerMinute":0,"maxWakePerHour":0,"batchWindowMs":8000,"directBatchWindowMs":1500,
        "noActionLimit":3,"maxWakeConfigReminders":2,"preSleepWaitEnabled":false,"preSleepWaitMs":300000,
        "lockAgentWakeOverride":true,"participationHintEnabled":true,"proactiveHintEnabled":true,
        "messageMergeEnabled":true,"messageMergeWaitMs":2000,"messageMergeMaxWaitMs":10000},
      "send":{"burstEnabled":true,"burstMaxMessages":8,"burstIntervalMinMs":1000,"burstIntervalMaxMs":3000,
        "longGapProbability":0.2,"longGapMinMs":5000,"longGapMaxMs":10000,"maxSendPerMinute":0,
        "maxSendPerHour":0,"maxMessageChars":500,"maxGapMs":10000,"gapBaseMs":800,"gapPerCharMs":20,"recommendedHint":""},
      "wait":{"defaultMs":30000,"minMs":5000,"maxMs":600000,"defaultQuietMs":10000,"minQuietAfterNewMs":10000},
      "context":{"recentLimit":100,"unreadLimit":30,"contextWindow":20},
      "proactive":{"enabled":false,"ownerPrivateEnabled":false,"checkIntervalMinMs":1800000,"checkIntervalMaxMs":5400000,
        "idleThresholdMs":900000,"probability":0.2},
      "sticker":{"enabled":false,"includeBuiltinStickers":false,"sendProbability":1,"maxListCount":250,"includeInPrompt":false,
        "promptMaxStickers":8,"syncTtlMs":60000,"collect":{"enabled":false,"maxPerMinute":0,"maxPerHour":0,"maxRemarkChars":50}},
      "feedback":{"maxLength":500,"notifyOwnerOnError":false},"repeatChain":{"enabled":false},
      "longForward":{"enabled":false},"groupWelcome":{"enabled":false,"template":"","mode":"template"}
    });
    for &(k, _) in TOOLS {
        v["tools"][k] = false.into();
    }
    // Disabled tools still have checkboxes on the original page.
    for k in [
        "collectSticker",
        "setStickerRemark",
        "stickerNote",
        "trpgDice",
    ] {
        v["tools"][k] = false.into();
    }
    v
}

const INVALID: &str = "invalid_social_config";
fn normalize(section: &str, k: &str, value: &Value, example: &Value) -> Result<Value> {
    if section == "wake"
        && !matches!(
            k,
            "recommendedHint"
                | "recommendedDefaultInfinite"
                | "recommendedSleepMinMs"
                | "recommendedSleepMaxMs"
                | "sleepMinMs"
                | "sleepMaxMs"
                | "maxWakeConfigReminders"
        )
    {
        return super::wake::normalize(k, value);
    }
    match example {
        Value::Bool(_) => value.as_bool().map(Value::from).ok_or(INVALID),
        Value::Number(_) => {
            let n = value.as_f64().ok_or(INVALID)?;
            let (min, max) = match k {
                "maxConcurrentTurns" => (0., 16.),
                "maxListCount" => (1., 500.),
                "promptMaxStickers" => (0., 30.),
                "contextWindow" | "recentLimit" | "unreadLimit" => (1., 500.),
                "autoReplyCheckMs" => (1000., 86400000.),
                "maxMessageChars" => (1., 65536.),
                "burstMaxMessages" => (1., 100.),
                "probability" | "longGapProbability" | "sendProbability" => {
                    return Ok(num_json(n.clamp(0., 1.)))
                }
                _ => (0., 86400000.),
            };
            Ok(num_json(n.round().clamp(min, max)))
        }
        Value::String(_) => {
            let s = value.as_str().ok_or(INVALID)?;
            if s.encode_utf16().count() > 4000
                || sensitive(s)
                || (k == "mode" && !matches!(s, "ai" | "template"))
            {
                return Err(INVALID);
            }
            Ok(s.into())
        }
        _ => Err(INVALID),
    }
}

// Build a clean projection by walking a fixed schema, never cloning the
// startup object into a response or into a saved preset.
fn patch(dst: &mut Value, raw: &Value, shape: &Value, section: &str, strict: bool) -> Result<()> {
    for (k, v) in raw.as_object().ok_or(INVALID)? {
        if section.is_empty() && k == "forceSyncSessions" && v.is_boolean() {
            continue;
        }
        let Some(example) = shape.get(k) else {
            if strict {
                return Err(INVALID);
            }
            continue;
        };
        if example.is_object() {
            if !v.is_object() {
                if strict {
                    return Err(INVALID);
                }
                continue;
            }
            if !dst[k].is_object() {
                dst[k] = json!({});
            }
            patch(&mut dst[k], v, example, k, strict)?;
        } else {
            match normalize(section, k, v, example) {
                Ok(value) => dst[k] = value,
                Err(e) if strict => return Err(e),
                _ => (),
            }
        }
    }
    Ok(())
}
fn cap(value: &mut Value, max: &Value) {
    if let Some(limit) = max.as_u64().filter(|n| *n > 0) {
        if value.as_u64().is_some_and(|n| n == 0 || n > limit) {
            *value = limit.into();
        }
    }
}
pub(super) fn initial(config: &Value) -> Value {
    let mut base = defaults();
    let shape = base.clone();
    for (k, example) in shape.as_object().unwrap() {
        if k == "tools" {
            continue;
        }
        let Some(v) = config.get(source(k)) else {
            continue;
        };
        if example.is_object() {
            let _ = patch(&mut base[k], v, example, k, false);
        } else if let Ok(value) = normalize("", k, v, example) {
            base[k] = value;
        }
    }
    let p = &config["policy"];
    cap(&mut base["maxConcurrentTurns"], &p["maxConcurrentTurns"]);
    base["enabled"] =
        (base["enabled"] == true && p["enabled"] != false && p["socialV2"]["enabled"] != false)
            .into();
    for &(tool, flag) in TOOLS {
        let mut granted = config["permissions"][flag] == true && p[flag] != false;
        if tool == "memory" {
            granted = [
                "canReadMemory",
                "canAppendMemory",
                "canUpdateMemory",
                "canRemoveMemory",
                "canAdjustAffection",
            ]
            .iter()
            .any(|f| config["permissions"][*f] == true && p[*f] != false);
        }
        if matches!(
            tool,
            "sendPoke"
                | "reactEmoji"
                | "recallMessage"
                | "reply"
                | "sendSticker"
                | "sendBurst"
                | "sendVoice"
                | "sendWebImage"
                | "sendSelfImage"
                | "sendGeneratedImage"
                | "codexGenerateImage"
        ) {
            granted &= config["permissions"]["canSendMessage"] == true
                && p["canSendMessage"] != false
                && config["send"]["auditAllowed"] == true;
        }
        if flag == "canSendMessage" {
            granted &= config["send"]["auditAllowed"] == true;
        }
        base["tools"][tool] =
            (granted && p["tools"][tool] != false && p["socialV2"]["tools"][tool] != false).into();
    }
    base
}

pub(super) fn validated(base: &Value, current: &Value, body: &Value) -> Result<Value> {
    let mut next = current.clone();
    patch(&mut next, body, base, "", true)?;
    if next.as_object().is_none_or(|o| o.is_empty()) {
        return Err(INVALID);
    }
    for k in ["enabled", "directReplyEnabled"] {
        if base[k] == false && next.get(k).is_some() {
            next[k] = false.into();
        }
    }
    if let Some(tools) = next.get_mut("tools").and_then(Value::as_object_mut) {
        for (k, v) in tools {
            if base["tools"][k] != true {
                *v = false.into();
            }
        }
    }
    if next.get("maxConcurrentTurns").is_some() {
        cap(&mut next["maxConcurrentTurns"], &base["maxConcurrentTurns"]);
    }
    for (section, field) in [
        ("send", "maxSendPerMinute"),
        ("send", "maxSendPerHour"),
        ("send", "maxMessageChars"),
        ("send", "burstMaxMessages"),
        ("wake", "maxWakePerMinute"),
        ("wake", "maxWakePerHour"),
        ("wait", "maxMs"),
        ("context", "recentLimit"),
        ("context", "unreadLimit"),
        ("context", "contextWindow"),
    ] {
        if next[section].get(field).is_some() {
            cap(&mut next[section][field], &base[section][field]);
        }
    }
    for (section, field) in [
        ("sticker", "enabled"),
        ("sticker", "includeBuiltinStickers"),
        ("send", "burstEnabled"),
    ] {
        if base[section][field] == false && next[section].get(field).is_some() {
            next[section][field] = false.into();
        }
    }
    if next["sticker"]["collect"].get("enabled").is_some() {
        next["sticker"]["collect"]["enabled"] = false.into();
    }
    if next["sticker"].get("includeInPrompt").is_some() {
        next["sticker"]["includeInPrompt"] = false.into();
    }
    if next["sticker"].get("sendProbability").is_some() {
        let ceiling = base["sticker"]["sendProbability"].as_f64().unwrap_or(1.);
        next["sticker"]["sendProbability"] = num_json(
            next["sticker"]["sendProbability"]
                .as_f64()
                .unwrap()
                .min(ceiling),
        );
    }
    Ok(next)
}

impl Settings {
    pub(super) fn legacy_preset(&mut self, saved: &Value) {
        if !saved["socialV2"].is_object() {
            return;
        }
        let mut overlay = json!({});
        if patch(&mut overlay, &saved["socialV2"], &self.base, "", false).is_err() {
            return;
        }
        if let Some(n) = saved["maxConcurrentTurns"].as_u64() {
            overlay["maxConcurrentTurns"] = n.into()
        }
        if let Ok(mut clean) = validated(&self.base, &json!({}), &overlay) {
            let limit = clean
                .as_object_mut()
                .unwrap()
                .remove("maxConcurrentTurns")
                .unwrap_or_else(|| self.base["maxConcurrentTurns"].clone());
            self.preset =
                json!({"savedAt":saved["savedAt"],"maxConcurrentTurns":limit,"socialV2":clean});
        }
    }
    pub(crate) fn limit(&self) -> Option<usize> {
        self.global
            .get("maxConcurrentTurns")
            .unwrap_or(&self.base["maxConcurrentTurns"])
            .as_u64()
            .map(|v| v as usize)
    }
    pub(crate) fn take_force_sync(&mut self) -> bool {
        std::mem::take(&mut self.force_sync)
    }
    pub(super) fn merged(&self) -> Value {
        let mut conf = self.base.clone();
        for (k, v) in self.global.as_object().into_iter().flatten() {
            if v.is_object() {
                for (field, value) in v.as_object().unwrap() {
                    if value.is_object() {
                        for (name, x) in value.as_object().unwrap() {
                            conf[k][field][name] = x.clone();
                        }
                    } else {
                        conf[k][field] = value.clone();
                    }
                }
            } else {
                conf[k] = v.clone();
            }
        }
        conf
    }
    pub(super) fn apply_sections(&self, input: &mut Value) {
        for &k in SECTIONS {
            if k == "tools" {
                if input["op"] != "console" {
                    for (flag, v) in self.global["tools"].as_object().into_iter().flatten() {
                        if v == false {
                            input["policy"]["tools"][flag] = false.into();
                        }
                    }
                }
            } else {
                for (field, value) in self.global[k].as_object().into_iter().flatten() {
                    input[source(k)][field] = value.clone();
                }
            }
        }
        for k in [
            "autoReplyCheckMs",
            "directReplyEnabled",
            "provideRecommendations",
        ] {
            if let Some(v) = self.global.get(k) {
                input[k] = v.clone();
            }
        }
    }
    pub(super) fn preset(&mut self, input: &Value, method: &str, body: &Value) -> Result<Value> {
        if input["key"] != "" || method != "POST" {
            return Err("console_denied");
        }
        let action = body
            .get("action")
            .map_or(Some("save"), Value::as_str)
            .ok_or(INVALID)?;
        match action {
            "save" => {
                let mut conf = self.merged();
                let obj = conf.as_object_mut().unwrap();
                let max = obj.remove("maxConcurrentTurns");
                for k in ["agentPreset", "repeatChain", "longForward", "groupWelcome"] {
                    obj.remove(k);
                }
                self.preset =
                    json!({"savedAt":input["now"],"socialV2":conf,"maxConcurrentTurns":max});
            }
            "clear" => self.preset = Value::Null,
            "apply" => {
                if !self.preset.is_object() {
                    return Err("no_custom_preset");
                }
                let mut patch = self.preset["socialV2"].clone();
                patch["maxConcurrentTurns"] = self.preset["maxConcurrentTurns"].clone();
                self.global = validated(&self.base, &self.global, &patch)?;
                self.force_sync = body["forceSyncSessions"] != false;
            }
            _ => return Err(INVALID),
        }
        let mut result = json!({"ok":true,"action":action,"customPreset":self.preset,"maxConcurrentTurns":self.limit()});
        if action == "apply" {
            result["config"] = self.social_config(input, "GET", &Value::Null)?["config"].take();
        }
        Ok(result)
    }
}
