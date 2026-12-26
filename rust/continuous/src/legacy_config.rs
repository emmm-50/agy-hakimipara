//! One-way configuration import. The returned line is accepted by --runtime
//! but does not start a listener, a child, a connection, or an online service.
//! Only explicitly mapped settings can survive this boundary.
mod files;
pub use files::{copy_audio, copy_avatar, media_digest};
mod policy;
mod settings;
use serde_json::{json, Value};
use std::path::Path;

#[derive(Default)]
struct Report {
    sensitive: usize,
    unsupported: usize,
}

fn take(v: &mut Value, k: &str) -> Value {
    v.as_object_mut()
        .and_then(|o| o.remove(k))
        .unwrap_or_default()
}
fn leaves(v: &Value) -> usize {
    match v {
        Value::Object(o) => o.values().map(leaves).sum(),
        Value::Array(a) => a.iter().map(leaves).sum(),
        Value::Null => 0,
        _ => 1,
    }
}
fn sensitive_name(raw: &str) -> bool {
    let key = raw.to_ascii_lowercase().replace(['_', '-'], "");
    [
        "token",
        "apikey",
        "apikeyenv",
        "secret",
        "password",
        "authorization",
        "headers",
        "credential",
        "credentials",
        "cookie",
        "cookies",
        "privatekey",
        "sessionid",
    ]
    .iter()
    .any(|k| key.ends_with(k))
}
fn sensitive(s: &str) -> bool {
    s.to_ascii_lowercase().contains("bearer ")
        || s.contains("-----BEGIN PRIVATE KEY")
        || hakimi_continuous::sensitive_text(s)
}
fn discard_secrets(v: &mut Value, report: &mut Report) {
    match v {
        Value::Object(m) => m.retain(|name, child| {
            if sensitive_name(name) {
                report.sensitive += 1;
                false
            } else {
                discard_secrets(child, report);
                true
            }
        }),
        Value::Array(a) => {
            for child in a {
                discard_secrets(child, report)
            }
        }
        Value::String(s) if sensitive(s) => {
            report.sensitive += 1;
            *v = Value::Null
        }
        _ => (),
    }
}

enum Kind {
    Bool,
    Integer,
    Number,
    Text,
}
fn copy(src: &mut Value, dst: &mut Value, fields: &str, kind: Kind) {
    for field in fields.split_whitespace() {
        let value = &src[field];
        let ok = match kind {
            Kind::Bool => value.is_boolean(),
            Kind::Integer => value.as_u64().is_some_and(|v| v <= 9_007_199_254_740_991),
            Kind::Number => value.is_number(),
            Kind::Text => value
                .as_str()
                .is_some_and(|s| s.len() <= 4096 && !s.contains('\0') && !sensitive(s)),
        };
        if ok {
            dst[field] = take(src, field)
        }
    }
}

pub fn load(source: &Path) -> Result<Value, String> {
    let batch = files::Batch::open(source)?;
    let mut raw = batch.config()?;
    let mut report = Report::default();
    discard_secrets(&mut raw, &mut report);
    let mut v2 = take(&mut raw, "socialV2");
    if v2.is_null() {
        v2 = json!({})
    }
    if !v2.is_object()
        || [&raw, &v2].iter().any(|cfg| {
            [
                "agy",
                "onebot",
                "role",
                "allow",
                "deny",
                "ignore",
                "tools",
                "voice",
                "wake",
                "privacy",
                "sharedMemory",
            ]
            .iter()
            .any(|k| cfg.get(*k).is_some_and(|x| !x.is_null() && !x.is_object()))
        })
    {
        return Err("invalid_legacy_config".into());
    }
    let state = batch.state("mode.json")?;
    let mode = match state
        .get("mode")
        .unwrap_or(&raw["mode"])
        .as_str()
        .map(str::trim)
    {
        Some("simulation" | "reserved2") => "reserved2",
        Some("closed-agent") => "closed-agent",
        Some("chat") => "chat",
        Some("reserved") => "reserved",
        None if state.get("mode").is_none() && raw.get("mode").is_none() => "reserved2",
        _ => "unconfigured",
    };
    take(&mut raw, "mode");
    let mut policy = policy::build(&mut raw, &mut v2, mode, &mut report);
    // The separate database importer owns the pause bit in social-v2.json.
    // Do not turn either pause bit into an immutable policy restriction.
    let config_paused = take(&mut v2, "paused") == true;
    policy["paused"] = false.into();
    let mut matrix = batch.state("bot-permissions.json")?;
    if matrix.get("roles").is_some_and(|v| !v.is_object()) {
        return Err("invalid_legacy_permissions".into());
    }
    discard_secrets(&mut matrix, &mut report);
    policy["botPermissions"] = policy::matrix(matrix, &policy, &mut report);
    policy["sharedMemory"] = json!({"enabled":false,"allowCatWritePublic":false});
    copy(
        &mut raw["sharedMemory"],
        &mut policy["sharedMemory"],
        "enabled injectOwnerPrivate injectGroupPublic allowCatWritePublic",
        Kind::Bool,
    );
    copy(
        &mut raw["sharedMemory"],
        &mut policy["sharedMemory"],
        "maxEntries promptInjectMax",
        Kind::Integer,
    );
    let mut permissions = policy::grants(&mut v2, &mut policy);
    // An operator's authenticated console still needs status, even when
    // the corresponding model tool was removed to save prompt tokens.
    for flag in ["canReadStatus", "canSetWakeConfig", "canWriteProfiles"] {
        permissions[flag] = true.into();
    }
    let contextual = v2["memoryV2"]["enabled"] != false;
    if contextual {
        permissions["canRecallProfiles"] = true.into();
        permissions["canRecallFacts"] = true.into();
    }
    let mut config = json!({
    "policy":policy,"permissions":permissions,"directReplyEnabled":false,
    "wake":{"maxWakePerMinute":1,"maxWakePerHour":12,"lockAgentWakeOverride":true},
    "send":{"auditAllowed":false,"contentGuard":true,"maxSendPerMinute":8,"maxSendPerHour":60,"maxMessageChars":500},
    "stickerConfig":{"enabled":true,"includeBuiltinStickers":true},
    "role":{},"roles":{},"roleOverrides":{},"initialPrompts":{},
    "contextGuard":{},"sharedPublicApproved":false,
    "groupStyleConfig":{},"slangConfig":{"enabled":false}
    });
    copy(
        &mut raw["role"],
        &mut config,
        "maxInjectChars",
        Kind::Integer,
    );
    copy(
        &mut raw["role"],
        &mut config["role"],
        "injectEveryNWakes",
        Kind::Integer,
    );
    copy(
        &mut raw["groupStyle"],
        &mut config["groupStyleConfig"],
        "enabled",
        Kind::Bool,
    );
    copy(
        &mut raw["groupStyle"],
        &mut config["groupStyleConfig"],
        "maxInjectItems maxInjectChars",
        Kind::Integer,
    );
    copy(
        &mut raw["slang"],
        &mut config["slangConfig"],
        "enabled autoExtract",
        Kind::Bool,
    );
    copy(
        &mut raw["slang"],
        &mut config["slangConfig"],
        "injectMax extractMinMessages extractCooldownMs",
        Kind::Integer,
    );
    // The persistent launcher opts into recall. A bare --runtime line
    // cannot request an SQLite read without a database.
    let memory_recall = take(&mut v2["memoryV2"], "enabled") != false
        && config["permissions"]["canRecallFacts"] == true;
    config["contextRequest"] = json!({});
    copy(
        &mut v2["memoryV2"],
        &mut config["contextRequest"],
        "injectMaxChars",
        Kind::Integer,
    );
    let global_preset = take(&mut raw, "agentPreset");
    let session_preset = take(&mut v2, "agentPreset");
    let preset = if mode == "reserved2"
        && session_preset
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    {
        session_preset
    } else {
        global_preset
    };
    if let Some(s) = preset.as_str().map(str::trim).filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !s.contains("..")
    }) {
        config["agentPreset"] = s.into();
    } else if !preset.is_null() {
        report.unsupported += 1
    }
    if preset.is_null() {
        config["agentPreset"] = if mode == "reserved2" {
            "qq-chat-v2"
        } else {
            "qq-chat"
        }
        .into();
    }
    // Older sessions store a label, not a command-line argument. An unknown
    // label must never silently fall back to the default model session.
    let review_preset = mode != "closed-agent"
        && !matches!(
            config["agentPreset"].as_str(),
            Some("qq-chat-v2" | "qq-chat" | "standard")
        );
    if review_preset {
        config["permissions"]["canWake"] = false.into();
    }
    let mut startup = settings::startup(&mut raw, &mut v2, &mut config, &batch.profile);
    settings::social(&mut v2, &mut config, &mut report);
    settings::roles(&batch, &mut config, &mut report)?;
    for (style, key, cap) in [
        (false, "slangEntries", 2000),
        (true, "groupStyleEntries", 300),
    ] {
        let mut clean = vec![];
        for mut row in batch.vocabulary(style)? {
            if !row.is_object() || clean.len() >= cap {
                report.unsupported += 1;
                continue;
            }
            let scope = row["scope"].as_str().unwrap_or_default().trim();
            let scope = if !style
                && matches!(scope, "" | "global")
                && (row["scope"].is_null() || row["scope"].is_string())
            {
                Some("global".to_owned())
            } else if style && scope.bytes().all(|b| b.is_ascii_digit()) {
                policy::scope(&format!("group:{scope}"), &config["policy"])
            } else {
                policy::scope(scope, &config["policy"])
            };
            let Some(scope) = scope.filter(|k| !style || k.starts_with("group:")) else {
                report.unsupported += 1;
                continue;
            };
            let mut dest = json!({"scope":scope});
            let fields = if style {
                "situation expression status source"
            } else {
                "content meaning usage example risk status source"
            };
            discard_secrets(&mut row, &mut report);
            copy(&mut row, &mut dest, fields, Kind::Text);
            copy(
                &mut row,
                &mut dest,
                "count updatedAt createdAt",
                Kind::Integer,
            );
            if style && (!dest["situation"].is_string() || !dest["expression"].is_string())
                || !style && !dest["content"].is_string()
            {
                report.unsupported += 1;
                continue;
            }
            clean.push(dest)
        }
        if !clean.is_empty() {
            config[key] = Value::Array(clean)
        }
    }
    let preset = take(&mut v2, "customPreset");
    if preset["socialV2"].is_object() && preset["savedAt"].is_i64() {
        config["legacyPreset"] = preset;
    }
    let choices = batch.model_selections(&config)?;
    let model_count = choices.as_object().map_or(0, |v| v.len());
    if model_count > 0 {
        startup["modelSelections"] = choices;
    }
    let skipped = classify(&mut raw, &mut v2, report.unsupported);
    report.unsupported = skipped["unsupported"].as_u64().unwrap_or(0) as usize;
    config["legacyImport"] = json!({
    "sourceMode":mode,"needsPresetReview":review_preset,"needsSelfUserId":config["policy"]["selfUserId"]=="",
    "sourceConfigPaused":config_paused,"memoryRecall":memory_recall,"skippedByCategory":skipped,
    "roleCount":config["roles"].as_object().unwrap().len(),
    "roleOverrideCount":config["roleOverrides"].as_object().unwrap().len(),
    "initialPromptCount":config["initialPrompts"].as_object().unwrap().len(),
    "sensitiveSkipped":report.sensitive,"unsupportedSkipped":report.unsupported,
    "startup":startup
    });
    if model_count > 0 {
        config["legacyImport"]["modelSelectionCount"] = model_count.into();
    }
    Ok(json!({"op":"init","config":config,"runtime":{"synthetic":true}}))
}

// Report only fixed labels and counts. Never surface unknown object names,
// which can themselves be credentials or private session identifiers.
fn classify(raw: &mut Value, v2: &mut Value, invalid: usize) -> Value {
    fn remove(v: &mut Value, keys: &str) -> usize {
        keys.split_whitespace()
            .map(|key| leaves(&take(v, key)))
            .sum()
    }
    let old_chat = remove(raw, "social ackMessage sendDelayMs questionTimeoutMs");
    let excluded = remove(raw, "bilibili douyin genericChannel");
    let local = remove(
        raw,
        "backend sessionCwd workspaceTitle consolePort security",
    ) + remove(&mut raw["agy"], "workspaceDir binaryPath backendMode")
        + remove(
            &mut raw["onebot"],
            "preset tokenInQuery launcher wsUrl httpUrl reversePath reversePort",
        )
        + remove(&mut v2["voice"], "allowAbsolutePath ffmpegPath")
        + remove(&mut raw["webSearch"], "baseURL");
    let inactive = remove(
        &mut raw["slang"],
        "inferenceThresholds autoResearch learnerPreset workspaceTitle",
    ) + remove(&mut raw["role"], "injectDedupeWindowMs")
        + remove(&mut v2["memoryV2"], "sleepHour sleepMinute")
        + remove(&mut v2["sticker"], "collect")
        + remove(
            &mut v2["tools"],
            "collectSticker stickerNote setStickerRemark",
        );
    let unsupported = leaves(raw) + leaves(v2);
    json!({"excludedModules":excluded,"legacyChat":old_chat,"deploymentSpecific":local,
        "inactiveFeatures":inactive,"invalidOrOutOfScope":invalid,"unsupported":unsupported,
        "total":excluded+old_chat+local+inactive+invalid+unsupported})
}
