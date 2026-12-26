//! Metadata-only plans derived from live, visible session rows. No external
//! resolution and no second index that could survive a recall or eviction.
pub(crate) mod stickers;
use crate::facts::text;
use crate::js::{js_to_string, safe_seq_i64};
use crate::session_tools::visible_recent;
use serde_json::{json, Value};

pub(crate) fn permission(op: &str) -> Option<&'static str> {
    Some(match op {
        "getVideo" => "canReadVideo",
        "getAudio" => "canReadAudio",
        "getImages" => "canReadImages",
        "getForwardMsg" => "canReadForward",
        "listStickers" => "canListStickers",
        "getStickerImage" => "canReadStickerImage",
        "evaluateStickerTurnGate" => "canSendSticker",
        _ => return None,
    })
}

fn reference(v: &Value) -> String {
    if v.is_string() {
        text(v).to_owned()
    } else if safe_seq_i64(Some(v)).is_some() {
        js_to_string(v)
    } else {
        String::new()
    }
}

fn visible(input: &Value) -> Vec<&Value> {
    let st = &input["st"];
    let unread = input["canReadUnread"] == true;
    let recent = input["canReadRecent"] == true;
    let mut messages = if recent {
        visible_recent(st, unread)
    } else {
        vec![]
    };
    if unread {
        messages.extend(st["unread"].as_array().into_iter().flatten());
    }
    // Ingestion can merge quoted media into the reply. A reply visible in
    // unread alone must not reveal a quoted message outside that buffer.
    let allowed: std::collections::HashSet<_> = messages
        .iter()
        .filter(|m| m["recalled"] != true && m["isRecalled"] != true)
        .map(|m| reference(&m["messageId"]))
        .filter(|s| !s.is_empty())
        .collect();
    messages.retain(|m| {
        m["recalled"] != true
            && m["isRecalled"] != true
            && (m["replyToMessageId"].is_null()
                || allowed.contains(&reference(&m["replyToMessageId"])))
    });
    messages
}

fn images(input: &Value) -> Value {
    let id = reference(&input["messageId"]);
    if id.is_empty() {
        return json!({"ok":false,"error":"invalid_message_id"});
    }
    let messages = visible(input);
    let found = messages
        .iter()
        .find(|m| reference(&m["messageId"]) == id)
        .or_else(|| messages.iter().find(|m| reference(&m["seq"]) == id));
    let mut media = vec![];
    let mut plan = vec![];
    if let Some(m) = found {
        for (i, item) in m["media"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .take(8)
        {
            if !(if input["op"] == "getVideo" {
                item["kind"] == "video"
            } else if input["op"] == "getAudio" {
                item["kind"] == "audio"
            } else {
                matches!(item["kind"].as_str(), Some("face" | "image" | "sticker"))
            }) {
                continue;
            }
            let mut row = json!({"index":i+1,"kind":item["kind"]});
            for k in ["faceId", "subType"] {
                let s = reference(&item[k]);
                if !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit()) {
                    row[k] = s.into();
                }
            }
            if let Some(s) = item["summary"]
                .as_str()
                .filter(|s| !crate::content_guard::sensitive(s) && !s.contains("://"))
            {
                row["summary"] =
                    crate::session_memory::clip(&crate::view::sanitize_str(s), 120).into();
            }
            media.push(row);
            plan.push(
                json!({"key":input["key"],"seq":m["seq"],"messageId":m["messageId"],"index":i+1}),
            );
        }
    }
    let mut out = json!({"ok":true,"messageId":id,"media":media,"images":[],"readPlan":plan,"mediaTimedOut":false});
    if media.is_empty() {
        out["note"] = "该消息没有可读取的图片/表情元数据".into();
    }
    out
}

fn forward(input: &Value) -> Value {
    let id = reference(&input["id"]);
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
    {
        return json!({"ok":false,"error":"invalid_forward_id"});
    }
    let messages = visible(input);
    let Some(m) = messages.iter().find(|m| {
        m["forwardIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == &id))
    }) else {
        return json!({"ok":false,"error":"forward_not_visible"});
    };
    json!({"ok":true,"key":input["key"],"id":id,"messages":[],"readPlan":{"key":input["key"],"seq":m["seq"],
        "id":id,"maxImages":if input["includeImages"]==true && input["canReadImages"]==true {5}else{0}}})
}

pub(crate) fn run(input: &Value, basis: &mut Value) -> Value {
    let op = text(&input["op"]);
    if !permission(op).is_some_and(|f| input[f] == true && basis[f] == true)
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || crate::js::js_truthy(&input["paused"])
    {
        return json!({"ok":false,"error":"tool_denied"});
    }
    match op {
        "getVideo" | "getAudio" | "getImages" => images(input),
        "getForwardMsg" => forward(input),
        _ if basis["stickerConfig"]["enabled"] == false => {
            json!({"ok":false,"error":"stickers_disabled"})
        }
        "listStickers" => stickers::list(input, basis),
        "getStickerImage" => stickers::image(input, basis),
        "evaluateStickerTurnGate" => stickers::gate(input, basis),
        _ => json!({"ok":false,"error":"unknown_operation"}),
    }
}
