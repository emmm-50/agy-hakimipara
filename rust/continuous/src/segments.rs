//! Offline projection of ordinary incoming message segments. No resolver or media IO.
mod card;

use crate::ingest::summary;
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy};
use crate::speaker::configured_speaker_probability;
use serde_json::{json, Value};

fn field(data: &Value, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|&key| data.get(key).filter(|v| !v.is_null()))
        .map(js_to_string)
        .unwrap_or_default()
}

fn nonempty(data: &Value, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|&key| data.get(key).filter(|v| js_truthy(v)))
        .map(js_to_string)
        .unwrap_or_default()
}

fn forward_id(raw: &str) -> &str {
    let id = js_trim(raw);
    if id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:.-/=+@".contains(&b))
    {
        id
    } else {
        ""
    }
}

fn media(kind: &str, d: &Value) -> Option<Value> {
    let url = js_to_string(&d["url"]);
    let file = js_to_string(&d["file"]);
    match kind {
        "face" => Some(
            json!({"kind":"face","faceId":js_to_string(&d["id"]),"url":url,
            "summary":summary(&js_to_string(&d["summary"]))}),
        ),
        "image" | "mface" => {
            let sticker = kind == "mface";
            Some(json!({
                "kind":if sticker {"sticker"} else {"image"}, "file":file, "url":url,
                "subType":if sticker {"1".to_owned()} else {field(d,&["sub_type","subType"])},
                "summary":summary(&js_to_string(&d["summary"])),
                "emojiId":field(d,&["emoji_id","emojiId"]),
                "emojiPackageId":field(d,&["emoji_package_id","emojiPackageId"]),
                "emojiKey":js_to_string(&d["key"])
            }))
        }
        "video" | "record" | "file" => {
            let (kind, name) = match kind {
                "video" => ("video", nonempty(d, &["summary", "file_name", "name"])),
                "record" => ("audio", nonempty(d, &["summary", "text"])),
                _ => {
                    let name = field(d, &["name", "file"]);
                    let name = js_trim(&name);
                    let kind = match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
                        "mp4" | "webm" | "mov" | "mkv" | "avi" => "video",
                        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "amr" => "audio",
                        _ => return None,
                    };
                    (kind, name.to_owned())
                }
            };
            Some(
                json!({"kind":kind,"file":file,"url":url,"fileId":field(d,&["file_id","fileId"]),"summary":summary(&name)}),
            )
        }
        _ => None,
    }
}

fn mention(input: &Value, id: &str, group: bool) -> String {
    if id == "all" {
        return "@全体成员".into();
    }
    if group {
        let self_id = input["event"]
            .get("self_id")
            .filter(|v| !v.is_null())
            .unwrap_or(&input["selfUserId"]);
        let name = if id == js_to_string(self_id) {
            nonempty(input, &["selfDisplayName", "selfNickname"])
        } else {
            input["mentionNames"][id]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        if !name.is_empty() {
            return format!("@{name}");
        }
    }
    format!("@{id}")
}

fn add_forward(ids: &mut Vec<String>, raw: &str) {
    let id = forward_id(raw);
    if !id.is_empty() && !ids.iter().any(|s| s == id) {
        ids.push(id.into());
    }
}

/// The caller has already authorized this session and any supplied quote.
/// A raw reply ID alone never grants access to history or proves authorship.
pub(crate) fn normalize(input: &mut Value) -> bool {
    let group = input["key"]
        .as_str()
        .is_some_and(|key| key.starts_with("group:"));
    let max = js_to_number(&input["mediaConfig"]["maxCount"]);
    let max = if max.is_finite() && max > 0. {
        max.round().clamp(1., 8.) as usize
    } else {
        5
    };
    let message = &input["event"]["message"];
    let mut text = message.as_str().unwrap_or_default().to_owned();
    let mut plain = text.clone();
    let mut mentions = Vec::new();
    let mut reply_id = None;
    let mut forwards = Vec::new();
    let mut media_items = Vec::new();
    let quote = &input["quote"];
    let verified_id = js_to_string(&quote["messageId"]);
    let mut matched = false;
    for seg in message.as_array().into_iter().flatten() {
        let d = &seg["data"];
        let kind = seg["type"].as_str().unwrap_or("未知");
        if media_items.len() < max {
            if let Some(item) = media(kind, d) {
                media_items.push(item);
            }
        }
        let part = match kind {
            "text" => js_to_string(&d["text"]),
            "at" => {
                let id = d.get("qq").map_or_else(
                    || "undefined".into(),
                    |v| {
                        if v.is_null() {
                            "null".into()
                        } else {
                            js_to_string(v)
                        }
                    },
                );
                let label = mention(input, &id, group);
                mentions.push(id);
                label
            }
            "face" => format!("[表情{}]", js_to_string(&d["id"])),
            "mface" if js_truthy(&d["summary"]) => {
                format!("[表情:{}]", js_to_string(&d["summary"]))
            }
            "mface" => "[表情]".into(),
            "image" => "[图片]".into(),
            "record" => "[语音]".into(),
            "video" => "[视频]".into(),
            "file" => format!("[文件{}]", js_to_string(&d["name"])),
            "markdown" if d["text"].is_null() && d["content"].is_null() => "[Markdown]".into(),
            "markdown" => field(d, &["text", "content"]),
            "reply" => {
                let id = js_to_string(&d["id"]);
                if !id.is_empty() {
                    reply_id.get_or_insert_with(|| id.clone());
                }
                if !verified_id.is_empty() && id == verified_id {
                    matched = true;
                    let pieces: Vec<_> = [&quote["sender"], &quote["text"]]
                        .into_iter()
                        .filter(|v| js_truthy(v))
                        .map(js_to_string)
                        .collect();
                    if !pieces.is_empty() {
                        text.push_str(&format!("[引用 {}]", pieces.join("：")));
                        continue;
                    }
                }
                text.push_str("[引用消息]");
                continue;
            }
            "forward" => {
                let raw = field(d, &["id", "res_id", "file_id", "forward_id"]);
                let id = forward_id(&raw);
                add_forward(&mut forwards, id);
                if id.is_empty() {
                    "[转发消息]".into()
                } else {
                    format!("[转发消息 id={id}]")
                }
            }
            "json" | "xml" => {
                let (label, id) = card::parse(kind, d);
                add_forward(&mut forwards, &id);
                label
            }
            _ => format!("[{kind}]"),
        };
        text.push_str(&part);
        plain.push_str(&part);
    }
    if matched {
        for id in quote["forwardIds"].as_array().into_iter().flatten() {
            add_forward(&mut forwards, &js_to_string(id));
        }
        media_items.extend(
            quote["media"]
                .as_array()
                .into_iter()
                .flatten()
                .take(max - media_items.len())
                .cloned(),
        );
    }
    let quoted_speaker = matched
        && group
        && configured_speaker_probability(input.get("wake"), &js_to_string(&quote["userId"]))
            .is_some_and(|v| v > 0.0);
    let quote_self = matched && input["quoteTargetIsSelf"] == true;
    if !matched {
        input["quote"] = Value::Null;
    }
    input["quoteTargetIsSelf"] = quote_self.into();
    input["mentions"] = mentions.into();
    input["replyToMessageId"] = reply_id.into();
    input["media"] = media_items.into();
    input["forwardIds"] = forwards.into();
    input["textContent"] = js_trim(&text).into();
    if !input["turn"].is_object() {
        input["turn"] = json!({});
    }
    let plain = js_trim(&plain);
    input["turn"]["plain"] = plain.into();
    !plain.is_empty() || quote_self || quoted_speaker
}
