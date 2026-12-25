//! Pure appendSocialV2Message for an already parsed, scope-checked incoming event.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, safe_seq_i64};
use crate::speaker::sanitize_display_name;
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use hakimi_bm25::text::{truncate_text_cut, truncate_text_tail_start};
use serde_json::{json, Value};

fn head(text: &str, limit: usize) -> String {
    let units: Vec<_> = text.encode_utf16().collect();
    String::from_utf16_lossy(&units[..truncate_text_cut(&units, limit)])
}

pub(crate) fn summary(text: &str) -> String {
    let mut clean = String::new();
    let mut previous_control = false;
    for c in text.chars() {
        let control = matches!(c, '\0'..='\x1f' | '\x7f' | '\u{2028}' | '\u{2029}');
        if !control {
            clean.push(c);
        } else if !previous_control {
            clean.push(' ');
        }
        previous_control = control;
    }
    head(js_trim(&clean), 60)
}

fn media_item(raw: &Value) -> Option<Value> {
    let kind = match raw["kind"].as_str() {
        Some(k @ ("face" | "sticker" | "video" | "audio")) => k,
        _ => "image",
    };
    let mut item = json!({"kind":kind});
    for field in ["file", "url", "faceId", "fileId", "emojiId", "subType"] {
        if js_truthy(&raw[field]) {
            item[field] = Value::String(js_to_string(&raw[field]));
        }
    }
    if js_truthy(&raw["summary"]) {
        item["summary"] = Value::String(summary(&js_to_string(&raw["summary"])));
    }
    let usable = if kind == "face" {
        js_truthy(&item["faceId"])
    } else {
        ["file", "url", "emojiId", "fileId"]
            .iter()
            .any(|&name| js_truthy(&item[name]))
    };
    usable.then_some(item)
}

fn sender(event: &Value, group: bool) -> String {
    let fields = if group {
        ["card", "nickname"]
    } else {
        ["nickname", "card"]
    };
    let raw = fields
        .iter()
        .map(|&name| &event["sender"][name])
        .find(|v| js_truthy(v));
    let name = sanitize_display_name(raw);
    if !name.is_empty() {
        name
    } else if group {
        event.get("user_id").map_or_else(
            || "undefined".into(),
            |v| {
                if v.is_null() {
                    "null".into()
                } else {
                    js_to_string(v)
                }
            },
        )
    } else {
        "私聊".into()
    }
}

pub(crate) fn push_bounded(slot: &mut Value, item: Value, limit: f64, default: usize) {
    let max = if limit.is_nan() || limit == 0.0 {
        default
    } else {
        limit.ceil() as usize
    };
    if slot.is_null() {
        *slot = Value::Array(Vec::new());
    }
    let items = slot.as_array_mut().expect("validated array");
    items.push(item);
    items.drain(..items.len().saturating_sub(max));
}

pub(crate) fn mention_topics(topics: &mut Value, plain: &str, now: &Value) {
    let Some(topics) = topics.as_array_mut() else {
        return;
    };
    let text: Vec<_> = plain.encode_utf16().collect();
    for topic in topics.iter_mut().filter(|t| t.is_object()) {
        // JS slice(0, 10) may end on the high half of a surrogate pair.
        let prefix: Vec<_> = js_to_string(&topic["text"])
            .encode_utf16()
            .take(10)
            .collect();
        let hit = js_truthy(&topic["text"])
            && !prefix.is_empty()
            && text.windows(prefix.len()).any(|w| w == prefix);
        if hit
            || topic["participants"].as_array().is_some_and(|people| {
                people
                    .iter()
                    .any(|p| js_truthy(p) && plain.contains(&js_to_string(p)))
            })
        {
            topic["lastMentionAt"] = now.clone();
        }
    }
}

/// Only mutate after validation and deduplication. Forward IDs and quotes are
/// already authorized by the caller. No persistence, timers or activity logging.
pub(crate) fn append(input: &mut Value) -> bool {
    let Some(key) = input["key"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    let event = &input["event"];
    let st = &input["st"];
    if !event.is_object()
        || !st.is_object()
        || !input["now"].is_number()
        || [
            &st["recentMessages"],
            &st["unread"],
            &input["seenMessageIds"],
        ]
        .iter()
        .any(|a| !a.is_null() && !a.is_array())
    {
        return false;
    }
    let seq = match st.get("lastUnreadSeq") {
        None | Some(Value::Null) => 1,
        Some(v) => match safe_seq_i64(Some(v)) {
            Some(n) if (0..MAX_SAFE_INTEGER as i64).contains(&n) => n + 1,
            _ => return false,
        },
    };
    let msg_id = event
        .get("message_id")
        .filter(|v| !v.is_null())
        .or_else(|| event.get("msg_id"))
        .map(js_to_string)
        .filter(|s| !s.is_empty());
    let scoped = msg_id.as_ref().map(|id| format!("{key}:{id}"));
    if let (Some(id), Some(scope)) = (&msg_id, &scoped) {
        if input["seenMessageIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == scope.as_str()))
            || st["recentMessages"].as_array().is_some_and(|recent| {
                recent.iter().any(|m| match m.get("messageId") {
                    None => id == "undefined",
                    Some(Value::Null) => id == "null",
                    Some(v) => js_to_string(v) == *id,
                })
            })
        {
            return false;
        }
    }
    let user_id = event
        .get("user_id")
        .filter(|v| !v.is_null())
        .unwrap_or(&event["sender"]["user_id"]);
    let user_id = (!user_id.is_null()).then(|| js_to_string(user_id));
    let quote = &input["quote"];
    let plain_value = &input["turn"]["plain"];
    let content = js_to_string(&input["textContent"]);
    let plain = (!plain_value.is_null()).then(|| js_to_string(plain_value));
    let plain = plain.as_deref().unwrap_or(&content);
    let text = if js_truthy(quote) {
        if js_truthy(plain_value) {
            plain
        } else {
            "[引用]"
        }
    } else {
        &content
    };
    let units: Vec<_> = plain.encode_utf16().collect();
    let media: Vec<_> = input["media"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(media_item)
        .collect();
    let forwards = input["forwardIds"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let owner = js_truthy(&input["isOwner"]);
    let now = input["now"].clone();
    let owner_label = if owner {
        format!("管理员（ownerQQ {}）", js_to_string(&input["ownerQQ"]))
    } else {
        String::new()
    };
    let mut msg = json!({
        "seq": seq,
        "messageId": msg_id,
        "sender": sender(event, key.starts_with("group:")),
        "userId": user_id,
        "text": head(text, 200),
        "plain": String::from_utf16_lossy(&units[..truncate_text_cut(&units, 200)]),
        "tail": String::from_utf16_lossy(&units[truncate_text_tail_start(&units, 200)..]),
        "quoteTargetIsSelf": js_truthy(&input["quoteTargetIsSelf"]),
        "isOwner": owner,
        "ownerLabel": owner_label,
        "isSelf": false,
        "media": media,
        "hasMedia": !media.is_empty(),
        "forwardIds": forwards,
        "hasForward": !forwards.is_empty(),
        "time": now
    });
    if js_truthy(quote) {
        msg["replyToMessageId"] = quote["messageId"].clone();
        msg["quote"] = json!({"sender":quote["sender"],"text":quote["text"]});
    }
    if js_truthy(&input["related"]) {
        msg["relatedSpeaker"] = input["related"].clone();
    }
    let recent_limit = js_to_number(&input["context"]["recentLimit"]);
    let unread_limit = js_to_number(&input["context"]["unreadLimit"]);
    let st = &mut input["st"];
    st["lastUnreadSeq"] = seq.into();
    st["lastIncomingAt"] = now.clone();
    if js_truthy(&st["notInGroup"]) {
        st["notInGroup"] = false.into();
    }
    for name in [
        "preSleepWaitSatisfiedAt",
        "preSleepWaitObservedAt",
        "preSleepWaitAccumMs",
    ] {
        st[name] = 0.into();
    }
    push_bounded(&mut st["recentMessages"], msg.clone(), recent_limit, 100);
    push_bounded(&mut st["unread"], msg, unread_limit, 30);
    if let Some(topics) = st.get_mut("activeTopics") {
        mention_topics(topics, plain, &now);
    }
    if let Some(scope) = scoped {
        push_bounded(&mut input["seenMessageIds"], scope.into(), 500.0, 500);
    }
    input["triggerSeq"] = seq.into();
    true
}
