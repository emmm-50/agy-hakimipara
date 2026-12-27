//! Optional, caller-supplied policy for an isolated session. The session owner
//! retains the last supplied policy. Message fields cannot grant permissions.
use crate::js::{js_to_string, js_trim, js_truthy};
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::Value;

fn id(value: &Value) -> String {
    if !(value.is_number() || value.is_string()) {
        return String::new();
    }
    let raw = js_to_string(value);
    let raw = js_trim(&raw);
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.into()
    } else {
        String::new()
    }
}

fn list(map: &Value, first: &str, second: &str) -> Vec<String> {
    map.get(first)
        .filter(|v| !v.is_null())
        .unwrap_or(&map[second])
        .as_array()
        .into_iter()
        .flatten()
        .map(id)
        .filter(|s| !s.is_empty())
        .collect()
}

// The text route evaluates autonomous actions, even when the sender is owner.
pub(crate) fn action(matrix: &Value, group: &str, name: &str) -> bool {
    if group.is_empty() {
        return true;
    }
    matrix["groups"][group][name]
        .as_bool()
        .or_else(|| matrix["roles"]["autonomous"][name].as_bool())
        .or_else(|| matrix["global"][name].as_bool())
        .unwrap_or(name != "atAll")
}

fn inbound(
    input: &Value,
    policy: &Value,
    private: bool,
    session_id: &str,
    explicit: bool,
    owner: &str,
) -> Option<bool> {
    let event = &input["event"];
    if event["post_type"] == "message_sent" {
        return None;
    }
    let sender = id(&event["user_id"]);
    let nested = id(&event["sender"]["user_id"]);
    if !sender.is_empty() && !nested.is_empty() && sender != nested {
        return None;
    }
    let sender = if sender.is_empty() { nested } else { sender };
    if sender.is_empty() || (private && sender != session_id) {
        return None;
    }
    if [
        &policy["selfUserId"],
        &input["selfUserId"],
        &event["self_id"],
    ]
    .iter()
    .any(|v| id(v) == sender)
    {
        return None;
    }
    if let Some(kind) = event["message_type"].as_str() {
        if kind != if private { "private" } else { "group" } {
            return None;
        }
    }
    if !private && !event["group_id"].is_null() && id(&event["group_id"]) != session_id {
        return None;
    }
    let is_owner = !owner.is_empty() && sender == owner;
    if !is_owner {
        if list(&policy["ignore"], "sendQQ", "senders").contains(&sender) {
            return None;
        }
        let sub = js_to_string(&event["sub_type"]);
        if private
            && !explicit
            && matches!(
                js_trim(&sub).to_ascii_lowercase().as_str(),
                "group" | "group_self" | "stranger" | "other"
            )
        {
            return None;
        }
    }
    Some(is_owner)
}

/// Consult again before each step. The owner also intersects this result with
/// the permissions frozen at preparation and does not trust completion flags.
pub(crate) fn apply(input: &mut Value, policy: &mut Option<Value>) -> bool {
    if let Some(next) = input.get("policy") {
        if !next.is_object() {
            return false;
        }
        *policy = Some(next.clone());
    }
    let Some(p) = policy.as_ref() else {
        return true;
    };
    let key = input["key"].as_str().unwrap_or_default();
    let Some((kind, session_id)) = key.split_once(':') else {
        return false;
    };
    if !matches!(kind, "group" | "private")
        || session_id.is_empty()
        || !session_id.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let private = kind == "private";
    let group = if private { "" } else { session_id };
    let (single, plural) = if private {
        ("private", "privates")
    } else {
        ("group", "groups")
    };
    let allow = list(&p["allow"], single, plural);
    let explicit = allow.iter().any(|s| s == session_id);
    let owner = id(&p["ownerQQ"])
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0 && n <= MAX_SAFE_INTEGER as u64)
        .map(|n| n.to_string())
        .unwrap_or_default();
    let owner_private = private && session_id == owner;
    let allowed = match p["mode"].as_str().unwrap_or("reserved2") {
        "closed-agent" => owner_private,
        "reserved2" | "reserved" | "chat" => {
            !list(&p["deny"], single, plural)
                .iter()
                .any(|s| s == session_id)
                && (owner_private
                    || explicit
                    || (allow.is_empty() && p["allowAllWhenEmpty"] == true))
        }
        _ => false,
    };
    let enabled = allowed
        && p["enabled"] != false
        && p["sessionAllowed"] != false
        && p["socialV2"]["enabled"] != false
        && input["enabled"] != false
        && input["sessionAllowed"] != false;
    if !enabled && !matches!(input["op"].as_str(), Some("confirm" | "confirmSend")) {
        return false;
    }
    let is_owner = if matches!(input["op"].as_str(), Some("incoming" | "enqueue")) {
        let Some(v) = inbound(input, p, private, session_id, explicit, &owner) else {
            return false;
        };
        v
    } else {
        false
    };
    let paused = js_truthy(&input["paused"])
        || js_truthy(&p["paused"])
        || js_truthy(&p["socialV2"]["paused"]);
    let muted = !private && (js_truthy(&input["muted"]) || js_truthy(&p["muted"]));
    let matrix = &p["botPermissions"];
    let tool = |name: &str| p["tools"][name] != false && p["socialV2"]["tools"][name] != false;
    let send = enabled
        && !paused
        && !muted
        && p["canSendMessage"] != false
        && input["canSendMessage"] != false
        && tool("sendMessage")
        // The original v2 flags govern only the legacy text aliases. The
        // unified tool and the direct reply path have independent grants.
        && (p["separateToolFlags"]==true || tool(if private { "sendPrivate" } else { "sendGroup" }))
        && action(matrix, group, "sendText");
    let at = send && action(matrix, group, "atMention");
    let allow_forward = action(matrix, group, "sendForward");
    let sticker = action(matrix, group, "sendSticker");
    let voice_allowed = action(matrix, group, "sendVoice");
    let image_allowed = action(matrix, group, "sendImage");
    let mode = p["mode"].as_str().unwrap_or("reserved2");
    let actions = [
        ("canSendPoke", "sendPoke", "sendPoke"),
        ("canReactEmoji", "reactEmoji", "emojiLike"),
        ("canRecallMessage", "recallMessage", "deleteMsg"),
    ]
    .map(|(field, name, act)| {
        (
            field,
            send && mode == "reserved2"
                && input[field] == true
                && p[field] != false
                && tool(name)
                && p["actions"][act] != false
                && action(matrix, group, act),
        )
    });
    let all = send && !private && action(matrix, group, "atAll");
    input["ownerQQ"] = if owner.is_empty() {
        Value::Null
    } else {
        owner.into()
    };
    input["isOwner"] = is_owner.into();
    let self_id = id(&p["selfUserId"]);
    if !self_id.is_empty() {
        input["selfUserId"] = Value::from(self_id.as_str());
        if input["event"].is_object() {
            input["event"]["self_id"] = self_id.into();
        }
    }
    input["paused"] = paused.into();
    input["muted"] = muted.into();
    input["canSendMessage"] = send.into();
    input["canAskAstra"] = (send
        && input["canAskAstra"] == true
        && p["canAskAstra"] != false
        && tool("askAstra")
        && p["astraScopes"]
            .as_array()
            .is_some_and(|keys| keys.contains(&input["key"])))
    .into();
    input["canAtMention"] = at.into();
    input["canAtAll"] = all.into();
    for (field, name) in [
        ("canReadUnread", "getUnread"),
        ("canReportFeedback", "feedback"),
        ("canUseReminders", "reminders"),
        ("canRepeatChain", "repeatChain"),
        ("canGroupWelcome", "groupWelcome"),
        ("canReadRecent", "getRecent"),
        ("canMarkRead", "markRead"),
        ("canSetWakeConfig", "setWakeConfig"),
        ("canAppendMemory", "memory"),
        ("canReadMemory", "memory"),
        ("canUpdateMemory", "memory"),
        ("canRemoveMemory", "memory"),
        ("canRecallFacts", "memory"),
        ("canReadHistory", "searchHistory"),
        ("canReadStatus", "socialState"),
        ("canReadAccountStatus", "status"),
        ("canReadPrompt", "getPrompt"),
        ("canReadActiveMembers", "getActiveMembers"),
        ("canReadUsage", "usage"),
        ("canReadSharedMemory", "memory"),
        ("canWriteSharedMemory", "memory"),
        ("canReadProfiles", "memory"),
        ("canWriteProfiles", "memory"),
        ("canAdjustAffection", "memory"),
        ("canRecallProfiles", "memory"),
        ("canMaintainFacts", "memory"),
        ("canReadForward", "getForwardMsg"),
        ("canListStickers", "listStickers"),
        ("canSendSticker", "sendSticker"),
        ("canReadStickerImage", "getStickerImage"),
        ("canReadImages", "getImages"),
        ("canSendVoice", "sendVoice"),
        ("canGetSelfImage", "getSelfImage"),
        ("canSendSelfImage", "sendSelfImage"),
        ("canSendGeneratedImage", "sendGeneratedImage"),
        ("canGenerateImage", "codexGenerateImage"),
        ("canSendWebImage", "sendWebImage"),
        ("canSearchWeb", "webSearch"),
        ("canFetchWeb", "webFetch"),
        ("canReadAudio", "getAudio"),
        ("canReadVideo", "getVideo"),
        ("canReadGroupStyle", "memory"),
        ("canReadSlang", "slangQuery"),
        ("canSubmitSlang", "slangSubmit"),
        ("canWaitMessages", "waitMessages"),
        ("canReadMyRecent", "getMyRecent"),
        ("canReadMessageDetail", "getMessageDetail"),
        ("allowLegacyMarkAll", "markRead"),
    ] {
        let contextual = p["separateToolFlags"] == true
            && input["op"] == "prepare"
            && matches!(field, "canRecallFacts" | "canRecallProfiles");
        input[field] =
            (enabled && input[field] == true && p[field] != false && (contextual || tool(name)))
                .into();
    }
    for (flag, act) in [
        ("canSendVoice", "sendVoice"),
        ("canSendSelfImage", "sendImage"),
        ("canGenerateImage", "sendImage"),
        ("canSendGeneratedImage", "sendImage"),
        ("canSendWebImage", "sendImage"),
    ] {
        if !send
            || p["actions"][act] == false
            || !(if act == "sendVoice" {
                voice_allowed
            } else {
                image_allowed
            })
        {
            input[flag] = false.into()
        }
    }
    input["canSendSticker"] = (input["canSendSticker"] == true && sticker).into();
    input["exposeUserId"] = (p["privacy"]["exposeUserId"] == true).into();
    input["canSendForward"] = (send
        && input["canSendForward"] == true
        && allow_forward
        && p["actions"]["sendForward"] != false)
        .into();
    for (flag, allowed) in actions {
        input[flag] = allowed.into();
    }
    input["canSendBurst"] = (send
        && !private
        && mode == "reserved2"
        && tool("sendBurst")
        && input["canSendBurst"] == true
        && p["canSendBurst"] != false)
        .into();
    input["canAdjustAffection"] = (input["canAdjustAffection"] == true
        && mode == "reserved2"
        && !paused
        && input["affectionConfig"]["enabled"] != false
        && input["affectionConfig"]["llmEvalEnabled"] != false)
        .into();
    input["canUseTextAliases"] = (send
        && tool(if private { "sendPrivate" } else { "sendGroup" })
        && mode == "reserved2"
        && p["canUseTextAliases"] != false
        && input["canUseTextAliases"] == true)
        .into();
    input["canReply"] = (input["canUseTextAliases"] == true
        && !private
        && input["canReply"] != false
        && p["canReply"] != false
        && tool("reply"))
    .into();
    if let Some(v) = matrix["limits"]["pokeCooldownSec"].as_u64() {
        input["pokeCooldownSec"] = v.into();
    }
    if mode != "reserved2" {
        input["canReadForward"] = false.into();
    }
    if !matches!(mode, "reserved2" | "closed-agent") {
        input["canReadImages"] = false.into();
    }
    true
}

// Only remove proposed content. A confirmed send remains an accounting fact.
pub(crate) fn redact(output: &mut Value) {
    for path in ["/turn/result/direct", "/turn/direct", "/direct"] {
        if let Some(direct) = output.pointer_mut(path) {
            if direct["kind"] != "silent" {
                *direct = Value::Null;
            }
        }
    }
}
