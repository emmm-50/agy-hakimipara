//! Offline MCP argument projection. Only the host owns the envelope. The
//! sessions dispatcher still checks the live turn and intersects permissions.
use crate::js::{js_to_number, js_trim, safe_seq_i64};
use serde_json::{json, Value};

const INVALID: &str = "invalid_tool_arguments";

fn id(v: &Value) -> bool {
    v.is_string() || v.is_number()
}

fn extra(v: &Value) -> bool {
    v.as_object().is_some_and(|obj| {
        obj.iter().all(|(key, v)| match key.as_str() {
            "target" | "pendingQuestion" | "motivation" => v.is_string(),
            "participants" => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            "expiresAtMs" => v.is_number(),
            _ => false,
        })
    })
}

// Keep MCP's narrower schema. The existing wake handler folds aliases,
// checks conflicts and applies session limits.
fn config(v: &Value) -> bool {
    v.as_object().is_some_and(|obj| {
        obj.iter().all(|(key, v)| match key.as_str() {
            "mode" | "sleepUntil" => v.is_string(),
            "infinite" => v.is_boolean(),
            "sleepMs" | "batchWindowMs" => v.is_number(),
            "triggers" => v.as_object().is_some_and(|triggers| {
                triggers.iter().all(|(k, v)| match k.as_str() {
                    "atMention" | "at" | "nameMention" | "name" | "question" | "poke"
                    | "anyMessage" => v.is_boolean(),
                    "speakerIds" => v
                        .as_array()
                        .is_some_and(|a| a.len() <= 20 && a.iter().all(id)),
                    "keywords" | "keyword" => {
                        v.is_string() || v.as_array().is_some_and(|a| a.iter().all(id))
                    }
                    "probability" | "prob" => v.is_number(),
                    _ => false,
                })
            }),
            _ => false,
        })
    })
}

fn argument(op: &str, key: &str, v: &Value) -> bool {
    match (op, key) {
        ("reportFeedback", "level") => matches!(v.as_str(), Some("info" | "warning" | "error")),
        ("reportFeedback" | "reminderAdd", "message") | ("reminderRemove", "id") => {
            v.as_str().is_some_and(|s| !js_trim(s).is_empty())
        }
        ("reminderAdd", "scheduleType") => {
            matches!(v.as_str(), Some("daily" | "weekdays" | "once"))
        }
        ("reminderAdd", "time" | "date") => v.is_string(),
        ("reminderAdd", "speakVoice") => v.is_boolean(),
        ("getPrompt", "section") => {
            matches!(v.as_str(), Some("role" | "config" | "memory" | "all"))
        }
        ("getImages", "messageId") => id(v),
        ("getForwardMsg", "id") => {
            safe_seq_i64(Some(v)).is_some() || v.as_str().is_some_and(|s| !js_trim(s).is_empty())
        }
        ("getForwardMsg", "includeImages") => v.is_boolean(),
        ("listStickers", "query") => v.is_string(),
        ("getStickerImage" | "sendSticker" | "sendMessage", "stickerId") => {
            v.as_str().is_some_and(|s| !js_trim(s).is_empty())
        }
        ("sendSticker", "replyToMessageId" | "atUserId") => id(v),
        ("listStickers", "count" | "limit") => v.is_number(),
        ("searchHistory", "query" | "sender" | "userId") => v.is_string(),
        ("searchHistory", "startTime" | "endTime") => id(v),
        ("searchHistory", "daysAgo" | "limit" | "offset")
        | ("getHistoryContext", "eventId" | "before" | "after" | "beforeId" | "limit") => {
            v.is_number()
        }
        ("getUnread" | "getRecent" | "getMyRecent" | "getActiveMembers", "limit")
        | ("getRecent", "offset")
        | ("waitForMessages", "timeoutMs" | "minNewMessages" | "quietMs") => v.is_number(),
        ("getUnread", "afterSeq")
        | ("markRead" | "setWakeConfig" | "sendMessage", "throughSeq") => {
            safe_seq_i64(Some(v)).is_some_and(|n| n >= 0)
        }
        ("setWakeConfig", "config") => config(v),
        ("sendMessage", "messages") => {
            v.is_string()
                || v.as_array()
                    .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string))
        }
        ("sendMessage", "replyToMessageId" | "atUserId") | ("getMessageDetail", "messageId") => {
            id(v)
        }
        ("waitForMessages", "purpose") => matches!(v.as_str(), Some("messages" | "reply")),
        ("appendMemory" | "getMemory" | "removeMemory", "category") => matches!(
            v.as_str(),
            Some("activeTopic" | "pendingThought" | "memberImpression")
        ),
        ("appendMemory" | "removeMemory", "content") | ("removeMemory", "target") => v.is_string(),
        ("appendMemory", "extra") => extra(v),
        _ => false,
    }
}

pub(crate) fn project(request: &Value) -> Result<Value, String> {
    let tool = &request["tool"];
    if request["op"] != "toolCall"
        || !request["key"].is_string()
        || !request["turnId"].is_string()
        || !request["now"].is_number()
        || !tool.as_object().is_some_and(|obj| {
            obj.len() == 2 && tool["name"].is_string() && tool["arguments"].is_object()
        })
    {
        return Err("invalid_tool_request".into());
    }
    let op = operation(tool["name"].as_str().unwrap()).ok_or("unsupported_tool")?;
    let mut out = json!({"op":op});
    for (k, v) in request.as_object().unwrap() {
        if k == "op" || k == "tool" {
            continue;
        }
        if !host_field(k) {
            return Err("invalid_tool_request".into());
        }
        out[k] = v.clone();
    }
    let args = &tool["arguments"];
    match op {
        "reportFeedback" if args["message"].is_null() => return Err(INVALID.into()),
        "reminderAdd"
            if ["scheduleType", "time", "message"]
                .iter()
                .any(|k| args[*k].is_null()) =>
        {
            return Err(INVALID.into())
        }
        "reminderRemove" if args["id"].is_null() => return Err(INVALID.into()),
        "getStickerImage" | "sendSticker" if args["stickerId"].is_null() => {
            return Err(INVALID.into())
        }
        "setWakeConfig" if args["config"].is_null() => return Err(INVALID.into()),
        "sendMessage" if args["messages"].is_null() => return Err(INVALID.into()),
        "getForwardMsg" if args["id"].is_null() => return Err(INVALID.into()),
        "getMessageDetail" | "getImages" if args["messageId"].is_null() => {
            return Err(INVALID.into())
        }
        "appendMemory" if args["content"].is_null() => return Err(INVALID.into()),
        "appendMemory" | "removeMemory" if args["category"].is_null() => return Err(INVALID.into()),
        "waitForMessages" => out["phase"] = "begin".into(),
        _ => {}
    }
    for (k, v) in args.as_object().unwrap() {
        if k == "key" || (op == "getMessageDetail" && k == "target") {
            if v != &request["key"] {
                return Err("scope_mismatch".into());
            }
            continue;
        }
        let mut value = v.clone();
        if op == "sendMessage" && k == "throughSeq" && v.is_string() {
            if js_trim(v.as_str().unwrap()).is_empty() {
                continue;
            }
            value = js_to_number(v).into();
        }
        if !argument(op, k, &value) {
            return Err(INVALID.into());
        }
        out[k] = value;
    }
    if matches!(op, "searchHistory" | "getHistoryContext") {
        if out["canReadHistory"] != true || out["canReadRecent"] != true {
            return Err("tool_denied".into());
        }
        if op == "getHistoryContext" && !out["eventId"].as_f64().is_some_and(|n| n > 0.) {
            out["op"] = "listHistoryPage".into();
        }
        if op == "searchHistory" {
            for (from, to) in [("startTime", "afterTs"), ("endTime", "beforeTs")] {
                if let Some(value) = args.get(from) {
                    let ms = timestamp(value);
                    if ms > 0. {
                        out[to] = ms.into();
                    }
                    out.as_object_mut().unwrap().remove(from);
                }
            }
            days_ago(&mut out, &args["daysAgo"]);
            out.as_object_mut().unwrap().remove("daysAgo");
        }
    }
    Ok(out)
}

fn timestamp(value: &Value) -> f64 {
    let numeric = value.is_number()
        || value
            .as_str()
            .is_some_and(|s| js_trim(s).bytes().all(|b| b.is_ascii_digit()));
    if !numeric {
        return crate::wake_config::sleep_ms(value).unwrap_or_default() as f64;
    }
    let n = js_to_number(value);
    if n > 0. && n < 1e12 {
        n * 1000.
    } else {
        n
    }
}

pub(crate) fn days_ago(input: &mut Value, days: &Value) {
    let days = js_to_number(days);
    if days > 0. && !(js_to_number(&input["afterTs"]) > 0.) {
        input["afterTs"] =
            (js_to_number(&input["now"]) - days.clamp(0.01, 365.) * 86_400_000.).into();
    }
}

pub(crate) fn host_field(name: &str) -> bool {
    matches!(
        name,
        "op" | "key"
            | "scope"
            | "sessionKey"
            | "turnId"
            | "now"
            | "enabled"
            | "sessionAllowed"
            | "paused"
            | "muted"
            | "policy"
            | "roleState"
            | "auditAllowed"
            | "allowLegacyMarkAll"
            | "canAtMention"
            | "canSendMessage"
            | "canWaitMessages"
            | "canReadActiveMembers"
            | "canSendForward"
            | "canReadProfiles"
            | "canReadMyRecent"
            | "canReadMessageDetail"
            | "canReadUnread"
            | "canReportFeedback"
            | "canUseReminders"
            | "canReadPrompt"
            | "canReadImages"
            | "canReadForward"
            | "canReadStickerImage"
            | "canSendSticker"
            | "canListStickers"
            | "canReadStatus"
            | "canReadHistory"
            | "canReadRecent"
            | "canMarkRead"
            | "canSetWakeConfig"
            | "canAppendMemory"
            | "canReadMemory"
            | "canUpdateMemory"
            | "canRemoveMemory"
    )
}

pub(crate) fn operation(name: &str) -> Option<&'static str> {
    Some(match name {
        "qq_get_active_members" => "getActiveMembers",
        "qq_report_feedback" => "reportFeedback",
        "qq_reminder_add" => "reminderAdd",
        "qq_reminder_list" => "reminderList",
        "qq_reminder_remove" => "reminderRemove",
        "qq_get_prompt" => "getPrompt",
        "qq_get_message_images" => "getImages",
        "qq_get_forward_msg" => "getForwardMsg",
        "qq_get_sticker_image" => "getStickerImage",
        "qq_send_sticker" => "sendSticker",
        "qq_list_stickers" => "listStickers",
        "qq_search_history" => "searchHistory",
        "qq_get_history_context" => "getHistoryContext",
        "qq_social_state" => "socialState",
        "qq_get_unread_messages" => "getUnread",
        "qq_get_recent_messages" => "getRecent",
        "qq_mark_read" => "markRead",
        "qq_set_wake_config" => "setWakeConfig",
        "qq_send_message" => "sendMessage",
        "qq_wait_for_messages" => "waitForMessages",
        "qq_get_my_recent_messages" => "getMyRecent",
        "qq_get_message_detail" => "getMessageDetail",
        "qq_memory_append" => "appendMemory",
        "qq_memory_query" => "getMemory",
        "qq_memory_remove" => "removeMemory",
        _ => return None,
    })
}
