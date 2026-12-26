use super::*;

pub(super) fn social(v: &mut Value, out: &mut Value, report: &mut Report) {
    copy(
        v,
        out,
        "enabled directReplyEnabled provideRecommendations",
        Kind::Bool,
    );
    copy(
        v,
        out,
        "autoReplyCheckMs initialPromptMaxChars",
        Kind::Integer,
    );
    let cap = out["initialPromptMaxChars"]
        .as_u64()
        .filter(|v| *v > 0)
        .unwrap_or(2000)
        .clamp(100, 8000);
    out["initialPromptMaxChars"] = cap.into();
    for (old,new,b,n,f,t) in [
 ("wake","wake","preSleepWaitEnabled recommendedDefaultInfinite recommendedAtMention recommendedNameMention recommendedQuestion recommendedPoke lockAgentWakeOverride participationHintEnabled proactiveHintEnabled messageMergeEnabled","preSleepWaitMs sleepMinMs sleepMaxMs recommendedSleepMinMs recommendedSleepMaxMs batchWindowMs directBatchWindowMs messageMergeWaitMs messageMergeMaxWaitMs maxWakePerMinute maxWakePerHour noActionLimit maxWakeConfigReminders staleChatMinutes staleSilentMinutes","recommendedProbability","defaultMode recommendedHint"),
 ("send","send","burstEnabled","burstMaxMessages burstIntervalMinMs burstIntervalMaxMs longGapMinMs longGapMaxMs maxSendPerMinute maxSendPerHour maxMessageChars maxGapMs gapBaseMs gapPerCharMs","longGapProbability","recommendedHint"),
 ("wait","wait","","defaultMs minMs maxMs defaultQuietMs minQuietAfterNewMs","",""),
 ("context","context","inlineWakeMessages privateReadGroupMemory","recentLimit unreadLimit contextWindow wakeMessageLimit wakeRecentLimit wakeMaxChars privateReadGroupMaxGroups privateReadGroupMaxMessages privateReadGroupMaxChars","",""),
 ("sticker","stickerConfig","enabled includeBuiltinStickers includeInPrompt","syncTtlMs maxListCount promptMaxStickers","sendProbability",""),
 ("media","mediaConfig","normalize","maxBytes maxPixels maxCount maxModelBytes maxLongEdge gifFrames gifTile normalizeTimeoutMs","",""),
 ("feedback","feedback","notifyOwnerOnError","maxLength","",""),
 ("proactive","proactive","enabled ownerPrivateEnabled","checkIntervalMinMs checkIntervalMaxMs idleThresholdMs","probability",""),
 ("repeatChain","repeatChain","enabled","threshold minDistinctUsers cooldownMs maxChars","",""),
 ("longForward","longForward","enabled","minChars minLines chunkMaxChars","",""),
 ("groupWelcome","groupWelcome","enabled","cooldownSec","","mode template"),
 ("silenceJudge","silenceJudge","","","threshold","mode"),
 ("affection","affectionConfig","enabled llmEvalEnabled autoBackgroundEval injectPromptStyle","passiveWarmupCap maxStepGain maxStepDrop highDamperThreshold negativeSpiralLimit dailyMaxDrop","highDamperMultiplier negativeSpiralDecay",""),
 ]{
 if !out[new].is_object(){out[new]=json!({})}
 for (fields,kind) in [(b,Kind::Bool),(n,Kind::Integer),(f,Kind::Number),(t,Kind::Text)]{
 copy(&mut v[old],&mut out[new],fields,kind)
 }
 }
    let wake = &mut v["wake"];
    copy(
        wake,
        &mut out["wake"],
        "speakerCooldownMs speakerWarmWindowMs speakerColdCooldownMs",
        Kind::Integer,
    );
    copy(
        wake,
        &mut out["wake"],
        "speakerColdProbability",
        Kind::Number,
    );
    for name in [
        "speakerAliases",
        "speakerProbabilities",
        "speakerColdProbabilities",
        "speakerRelatedProbabilities",
        "speakerRelatedColdProbabilities",
    ] {
        let entries = take(wake, name);
        for (id, value) in entries.as_object().into_iter().flatten() {
            let valid = !id.starts_with('0')
                && id
                    .parse::<u64>()
                    .is_ok_and(|n| n > 0 && n <= 9_007_199_254_740_991)
                && if name == "speakerAliases" {
                    value.as_array().is_some_and(|a| {
                        a.len() <= 100
                            && a.iter().all(|v| {
                                v.as_str().is_some_and(|s| s.len() <= 512 && !sensitive(s))
                            })
                    })
                } else {
                    value.as_f64().is_some_and(|v| (0.0..=1.0).contains(&v))
                };
            if valid {
                out["wake"][name][id] = value.clone()
            } else {
                report.unsupported += 1;
            }
        }
    }
    let keywords = take(&mut v["wake"], "recommendedKeywords");
    if let Some(words) = keywords.as_array() {
        let kept: Vec<_> = words
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !sensitive(s))
            .take(80)
            .collect();
        report.unsupported += words.len() - kept.len();
        out["wake"]["recommendedKeywords"] = json!(kept)
    }
    let hints = take(&mut v["wake"], "sessionHintOverrides");
    for (k, fields) in hints.as_object().into_iter().flatten() {
        let Some(key) = policy::scope(k, &out["policy"]) else {
            report.unsupported += 1;
            continue;
        };
        let mut value = json!({});
        copy(
            &mut fields.clone(),
            &mut value,
            "participationHintEnabled proactiveHintEnabled",
            Kind::Bool,
        );
        if !value.as_object().unwrap().is_empty() {
            out["wake"]["sessionHintOverrides"][key] = value
        }
    }
}

pub(super) fn roles(
    batch: &files::Batch,
    out: &mut Value,
    report: &mut Report,
) -> Result<(), String> {
    let roles = batch.roles(report)?;
    let state = batch.state("current-role.json")?;
    out["roleMode"] = if state["mode"] == "silent" {
        "silent"
    } else {
        "active"
    }
    .into();
    if let Some(name) = state["role"].as_str().filter(|v| !v.trim().is_empty()) {
        if roles.get(name.trim()).is_some() {
            out["currentRole"] = name.trim().into()
        } else {
            report.unsupported += 1
        }
    }
    for (raw, role) in state["overrides"].as_object().into_iter().flatten() {
        let name = role.as_str().unwrap_or("").trim();
        if let Some(key) = policy::scope(raw, &out["policy"]).filter(|_| roles.get(name).is_some())
        {
            out["roleOverrides"][key] = name.into()
        } else {
            report.unsupported += 1
        }
    }
    out["roles"] = roles;
    let prompts = batch.state("initial-prompts.json")?;
    let max = out["initialPromptMaxChars"].as_u64().unwrap_or(2000) as usize;
    for (raw, v) in prompts.as_object().into_iter().flatten() {
        let Some(key) = policy::scope(raw, &out["policy"]) else {
            report.unsupported += 1;
            continue;
        };
        let text = v.get("text").unwrap_or(v).as_str().unwrap_or("").trim();
        if sensitive(text) {
            report.sensitive += 1;
            continue;
        }
        if text.is_empty() || text.encode_utf16().count() > max {
            report.unsupported += 1;
            continue;
        }
        out["initialPrompts"][key] = text.into();
    }
    Ok(())
}

fn path_ok(s: &str) -> bool {
    s.len() <= 256
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}
fn endpoint(url: &str, scheme: &str) -> bool {
    let Some(rest) = url
        .strip_prefix(scheme)
        .and_then(|v| v.strip_prefix("://127.0.0.1:"))
    else {
        return false;
    };
    let (port, path) = rest.split_once('/').unwrap_or((rest, ""));
    port.parse::<u16>().is_ok_and(|p| p >= 1024 && p != 3120) && path_ok(path)
}
fn platform(old: &mut Value) -> Value {
    let mode = old["mode"].as_str().unwrap_or("ws-reverse");
    if !matches!(mode, "ws" | "ws-reverse" | "hybrid") {
        return Value::Null;
    }
    let mut cfg = json!({"mode":mode});
    if mode == "ws" || mode == "hybrid" && !old["wsUrl"].as_str().unwrap_or("").is_empty() {
        if !endpoint(old["wsUrl"].as_str().unwrap_or(""), "ws") {
            return Value::Null;
        }
        cfg["wsUrl"] = take(old, "wsUrl")
    } else {
        if old["reversePath"]
            .as_str()
            .is_some_and(|s| !s.trim_matches('/').is_empty() && path_ok(s))
        {
            cfg["reversePath"] = take(old, "reversePath")
        }
        cfg["reversePort"] = 0.into();
    }
    if cfg["mode"] == "hybrid" {
        if !endpoint(old["httpUrl"].as_str().unwrap_or(""), "http") {
            return Value::Null;
        }
        cfg["httpUrl"] = take(old, "httpUrl")
    }
    take(old, "mode");
    copy(
        old,
        &mut cfg,
        "requestTimeoutMs silenceWarnMs",
        Kind::Integer,
    );
    cfg
}
pub(super) fn startup(raw: &mut Value, v2: &mut Value, out: &mut Value, profile: &str) -> Value {
    let agy = &mut raw["agy"];
    let mut model = json!({"mode":"stream","model":crate::runtime::DEFAULT_MODEL,"effort":"low"});
    if agy["model"].as_str().is_some_and(|s| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.len() <= 128
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !sensitive(s)
    }) {
        model["model"] = take(agy, "model");
    }
    if matches!(
        agy["effort"].as_str(),
        Some("low" | "medium" | "high" | "xhigh" | "none" | "max")
    ) {
        model["effort"] = take(agy, "effort");
    }
    copy(agy, out, "maxConcurrentTurns", Kind::Integer);
    copy(
        agy,
        &mut model,
        "turnTimeoutMs warmIdleTtlMs maxWarmProcesses maxThinkingMs maxThinkingChars",
        Kind::Integer,
    );
    // Match bridge.js when a legacy config carries an invalidly low limit.
    for (key, min, max, default, disable) in [
        ("maxThinkingMs", 10000, 300000, 75000, true),
        ("maxThinkingChars", 500, 50000, 5500, true),
        ("warmIdleTtlMs", 60000, 86400000, 7200000, false),
        ("turnTimeoutMs", 10000, u64::MAX, 600000, false),
    ] {
        if let Some(n) = model[key].as_u64() {
            model[key] = if n == 0 && disable {
                0
            } else if n < min {
                default
            } else {
                n.min(max)
            }
            .into();
        }
    }
    // backendMode selects the CLI, not its stdin protocol.
    out["model"] = model["model"].clone();
    out["effort"] = model["effort"].clone();
    if agy["backendMode"] == "agy-cli" {
        take(agy, "backendMode");
    }
    copy(
        &mut agy["contextGuard"],
        &mut out["contextGuard"],
        "enabled",
        Kind::Bool,
    );
    copy(
        &mut agy["contextGuard"],
        &mut out["contextGuard"],
        "maxContextTokens maxTurnsPerConv idleResetMinutes idleMinTokens carryoverMessages",
        Kind::Integer,
    );
    let mut services = json!({"enabled":false,"online":false,"profile":profile,"imagegen":{"enabled":false},"web":{},"voice":{"enabled":false,"online":false,"dir":"audio","tts":{}}});
    let voice = &mut v2["voice"];
    let dest = &mut services["voice"];
    copy(voice, dest, "enabled autoReadback", Kind::Bool);
    copy(
        voice,
        dest,
        "maxSeconds maxBytes maxPerMinute maxPerHour",
        Kind::Integer,
    );
    copy(voice, dest, "defaultVolume", Kind::Number);
    if voice["loudness"]
        .as_f64()
        .is_some_and(|v| (-40.0..=-5.0).contains(&v))
    {
        dest["loudness"] = take(voice, "loudness");
    } else if matches!(
        voice["loudness"].as_str(),
        Some("quiet" | "normal" | "loud")
    ) {
        dest["loudness"] = take(voice, "loudness");
    }
    if let Some(dir) = voice["dir"].as_str().map(str::trim) {
        let sub = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
        if Path::new(sub).starts_with("audio")
            && Path::new(sub)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !sub.contains(['\\', ':', '\0'])
        {
            dest["dir"] = sub.into();
            take(voice, "dir");
        } else if !sub.is_empty() {
            // Never silently point a custom library at another audio folder.
            dest["enabled"] = false.into();
        }
    }
    let tts = &mut voice["tts"];
    let target = &mut dest["tts"];
    copy(
        tts,
        target,
        "enabled fallbackToSystem fallbackToText",
        Kind::Bool,
    );
    copy(tts, target, "maxTextChars", Kind::Integer);
    copy(
        tts,
        target,
        "doubaoSpeedRatio googlecloudSpeakingRate googlecloudPitch googlecloudVolumeGainDb",
        Kind::Number,
    );
    copy(tts,target,"engine voice rate pitch doubaoVoice doubaoResourceId geminiModel geminiVoice googlecloudLanguageCode googlecloudVoice googlecloudEffectsProfile openaiModel openaiVoice gptsovitsPromptLang gptsovitsTextLang",Kind::Text);
    let web = &mut raw["webSearch"];
    if matches!(web["provider"].as_str(), Some("bing" | "auto" | "deepseek")) {
        services["web"]["provider"] = take(web, "provider")
    }
    copy(
        web,
        &mut services["web"],
        "maxUses maxTokens maxResults timeoutMs",
        Kind::Integer,
    );
    copy(web, &mut services["web"], "model", Kind::Text);
    let mut startup = json!({"model":model,"services":services,"console":{}});
    let ob = platform(&mut raw["onebot"]);
    if !ob.is_null() {
        startup["onebot"] = ob
    }
    startup
}
