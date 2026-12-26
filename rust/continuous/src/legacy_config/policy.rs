use super::*;

fn id(v: &Value) -> Option<String> {
    let n = match v {
        Value::Number(n) => n.as_u64()?,
        Value::String(raw) => {
            let raw = raw.trim();
            if !raw.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            raw.parse::<u64>().ok()?
        }
        _ => return None,
    };
    (1..=9_007_199_254_740_991)
        .contains(&n)
        .then(|| n.to_string())
}

pub(super) fn scope(raw: &str, p: &Value) -> Option<String> {
    let (kind, num) = raw.trim().split_once(':')?;
    let k = match kind {
        "group" => "groups",
        "private" => "private",
        _ => return None,
    };
    let n = id(&json!(num))?;
    let contains = |v: &Value| {
        v[k].as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == &n))
    };
    let owner = kind == "private" && p["ownerQQ"] == n;
    if contains(&p["deny"]) || !owner && (!contains(&p["allow"]) || p["mode"] == "closed-agent") {
        return None;
    }
    Some(format!("{kind}:{n}"))
}
fn ids(raw: &mut Value, a: &str, b: &str, allow: bool, report: &mut Report) -> Value {
    let v = if !raw[a].is_null() {
        take(raw, a)
    } else {
        take(raw, b)
    };
    let mut out = Vec::new();
    for entry in v.as_array().into_iter().flatten() {
        if let Some(n) = id(entry) {
            // JS compares allow-list strings literally. Do not turn "001" into
            // an authorization for "1" by canonicalizing an old malformed allow.
            if !allow || entry.as_str().is_none_or(|s| s.trim() == n) {
                if !out.contains(&n) {
                    out.push(n)
                }
                continue;
            }
        }
        report.unsupported += 1;
    }
    if !v.is_null() && !v.is_array() {
        report.unsupported += 1
    }
    json!(out)
}
pub(super) fn build(raw: &mut Value, v2: &mut Value, mode: &str, report: &mut Report) -> Value {
    let self_id =
        id(&take(raw, "selfUserId")).or_else(|| id(&take(&mut raw["onebot"], "selfUserId")));
    let owner = id(&take(raw, "ownerQQ"));
    // Console reads still use the original allow/deny and owner policy.
    // The right to wake a model is an independent, stricter grant.
    let supported = matches!(mode, "reserved2" | "closed-agent" | "chat" | "reserved");
    let mut p = json!({"selfUserId":self_id.as_deref().unwrap_or(""),"ownerQQ":owner,"mode":mode,
 "enabled":supported,"separateToolFlags":true,
 "allowAllWhenEmpty":false,"privacy":{"exposeUserId":v2["privacy"]["exposeUserId"]==true}});
    take(&mut v2["privacy"], "exposeUserId");
    if raw["allowAllWhenEmpty"] == false {
        take(raw, "allowAllWhenEmpty");
    }
    for kind in ["allow", "deny"] {
        let src = &mut raw[kind];
        let private = ids(src, "private", "privates", kind == "allow", report);
        let groups = ids(src, "groups", "group", kind == "allow", report);
        p[kind] = json!({"groups":groups,"private":private});
    }
    p["ignore"] = json!({"sendQQ":ids(&mut raw["ignore"],"sendQQ","senders",false,report)});
    p
}

pub(super) fn matrix(mut data: Value, policy: &Value, report: &mut Report) -> Value {
    let fields="sendText atMention atAll sendSticker sendImage sendVoice sendPoke emojiLike deleteMsg sendForward webSearch";
    let mut m = json!({"global":{},"roles":{},"groups":{},"limits":{"maxImagesPerTurn":2,"maxAtsPerMessage":3,"pokeCooldownSec":60}});
    copy(&mut data["global"], &mut m["global"], fields, Kind::Bool);
    for role in ["owner", "member", "autonomous"] {
        m["roles"][role] = json!({"atAll":false});
        copy(
            &mut data["roles"][role],
            &mut m["roles"][role],
            fields,
            Kind::Bool,
        );
    }
    if let Some(groups) = data["groups"].as_object_mut() {
        for (k, values) in groups {
            if scope(&format!("group:{k}"), policy).is_none() {
                continue;
            }
            m["groups"][k] = json!({});
            copy(values, &mut m["groups"][k], fields, Kind::Bool);
        }
    }
    copy(
        &mut data["limits"],
        &mut m["limits"],
        "maxImagesPerTurn maxAtsPerMessage pokeCooldownSec",
        Kind::Integer,
    );
    report.unsupported += leaves(&data);
    m
}

pub(super) fn grants(v2: &mut Value, p: &mut Value) -> Value {
    // Only local administrative capabilities. There is no listener in the
    // imported envelope. Management still requires a separate trusted launch.
    let mut grants = json!({});
    for field in "canUseConsole canManageGateway canManageRuntime canTestSend canManageSlang canManageGroupStyle canManageInitialPrompts canManageRoles canManageModels canManageWhitelist canManagePermissions canManageActivity canManageSilence canManageContextGuard canReadToolLog canReadFeedback canReadUsage canManageVoice canManageImages canInjectTurn canAbortTurn canResetSession canPersistConsoleSettings".split_whitespace(){
 grants[field]=true.into()
 }
    let mut tools = json!({});
    for (tool,flags) in [
 ("status","canReadAccountStatus"),("getContacts","canReadContacts"),("getPrompt","canReadPrompt"),("getUnread","canReadUnread"),("getRecent","canReadRecent"),("socialState","canReadStatus"),
 ("getActiveMembers","canReadActiveMembers"),("getMyRecent","canReadMyRecent"),("getMessageDetail","canReadMessageDetail"),
 ("setWakeConfig","canSetWakeConfig"),("markRead","canMarkRead"),("waitMessages","canWaitMessages"),("feedback","canReportFeedback"),
 ("getImages","canReadImages"),("getVideo","canReadVideo"),("getAudio","canReadAudio"),("getForwardMsg","canReadForward"),
 ("sendMessage","canSendMessage"),("sendBurst","canSendBurst"),("sendGroup",""),("sendPrivate",""),("reply","canUseTextAliases"),
 ("sendPoke","canSendPoke"),("reactEmoji","canReactEmoji"),("recallMessage","canRecallMessage"),
 ("sendSticker","canSendSticker"),("getStickerImage","canReadStickerImage"),("listStickers","canListStickers"),
 ("getSelfImage","canGetSelfImage"),("sendSelfImage","canSendSelfImage"),("sendGeneratedImage","canSendGeneratedImage"),
 ("sendVoice","canSendVoice"),("sendWebImage","canSendWebImage"),("codexGenerateImage","canGenerateImage"),
 ("webSearch","canSearchWeb"),("webFetch","canFetchWeb"),("searchHistory","canReadHistory"),
 ("slangQuery","canReadSlang"),("slangSubmit","canSubmitSlang"),("reminders","canUseReminders canManageReminders"),
 ("memory","canReadMemory canAppendMemory canUpdateMemory canRemoveMemory canMaintainFacts canRecallFacts canReadProfiles canWriteProfiles canAdjustAffection canRecallProfiles canReadGroupStyle"),
 ]{
 let setting=take(&mut v2["tools"],tool);
 let default=!matches!(tool,"sendVoice"|"webSearch"|"webFetch"|"codexGenerateImage");
 let enabled=if setting.is_null(){default}else{setting==true};
 tools[tool]=enabled.into();
 for flag in flags.split_whitespace(){grants[flag]=enabled.into()}
 }
    grants["canReadVideo"] = (tools["getVideo"] == true && tools["getImages"] == true).into();
    grants["canReadAudio"] = (tools["getAudio"] == true && tools["getImages"] == true).into();
    grants["canWake"] = (p["selfUserId"].as_str().is_some_and(|s| !s.is_empty())
        && v2["enabled"] != false
        && matches!(p["mode"].as_str(), Some("reserved2" | "closed-agent")))
    .into();
    grants["canSendForward"] = (v2["longForward"]["enabled"] == true).into();
    for (flag, key) in [
        ("canGroupWelcome", "groupWelcome"),
        ("canRepeatChain", "repeatChain"),
    ] {
        grants[flag] = (v2[key]["enabled"] == true && v2["tools"][key] != false).into();
    }
    let shared = p["sharedMemory"]["enabled"] == true && tools["memory"] == true;
    grants["canReadSharedMemory"] = shared.into();
    grants["canWriteSharedMemory"] = shared.into();
    p["tools"] = tools;
    grants
}
