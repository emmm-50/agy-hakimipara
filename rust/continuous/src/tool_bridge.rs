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
        ("getUnread" | "getRecent" | "getMyRecent", "limit")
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
    let op = match tool["name"].as_str().unwrap() {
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
        _ => return Err("unsupported_tool".into()),
    };
    let mut out = json!({"op":op});
    for (k, v) in request.as_object().unwrap() {
        match k.as_str() {
            "op" | "tool" => continue,
            "key"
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
            | "canReadMyRecent"
            | "canReadMessageDetail"
            | "canReadUnread"
            | "canReadRecent"
            | "canMarkRead"
            | "canSetWakeConfig"
            | "canAppendMemory"
            | "canReadMemory"
            | "canUpdateMemory"
            | "canRemoveMemory" => out[k] = v.clone(),
            _ => return Err("invalid_tool_request".into()),
        }
    }
    let args = &tool["arguments"];
    match op {
        "setWakeConfig" if args["config"].is_null() => return Err(INVALID.into()),
        "sendMessage" if args["messages"].is_null() => return Err(INVALID.into()),
        "getMessageDetail" if args["messageId"].is_null() => return Err(INVALID.into()),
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
    Ok(out)
}
