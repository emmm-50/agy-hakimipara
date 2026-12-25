//! A projection of already reserved text. Neither forwarding nor its plain
//! fallback changes the approved candidates, delays, or confirmation protocol.
use crate::js::js_trim;
use crate::session_memory::clip;
use serde_json::{json, Value};

fn neutralize(raw: &str) -> String {
    let mut s = raw.to_owned();
    for marker in ["[CQ:", "[cq:", "[cQ:", "[Cq:"] {
        s = s.replace(marker, "[CQ：");
    }
    s
}

fn segment(raw: &str) -> Value {
    json!({"type":"text","data":{"text":neutralize(raw)}})
}

fn chunks(raw: &str, limit: usize) -> Vec<String> {
    let mut result = vec![];
    let mut buf = String::new();
    for para in raw.split("\n\n").map(js_trim).filter(|s| !s.is_empty()) {
        let size = para.encode_utf16().count();
        if !buf.is_empty() {
            if buf.encode_utf16().count() + 2 + size <= limit {
                buf.push_str("\n\n");
                buf.push_str(para);
                continue;
            }
            result.push(std::mem::take(&mut buf));
        }
        if size <= limit {
            buf = para.to_owned();
        } else {
            // Keep each Unicode scalar intact at a UTF-16 boundary.
            let mut rest = para;
            while !rest.is_empty() {
                let part = clip(rest, limit);
                rest = &rest[part.len()..];
                result.push(part);
            }
        }
    }
    if !buf.is_empty() {
        result.push(buf);
    }
    result
}

fn forward(message: &str, basis: &Value) -> Option<Vec<Value>> {
    let cfg = &basis["longForward"];
    if basis["canSendForward"] != true || cfg["enabled"] == false {
        return None;
    }
    let setting = |k: &str, default: usize, min, max| {
        cfg[k]
            .as_f64()
            .map_or(default, |x| x.round() as usize)
            .clamp(min, max)
    };
    let raw = js_trim(message);
    if raw.is_empty()
        || raw.encode_utf16().count() < setting("minChars", 280, 120, 2000)
            && raw.split('\n').count() < setting("minLines", 8, 4, 40)
    {
        return None;
    }
    let id = crate::facts::uid(&basis["selfUserId"]);
    let id = if id.is_empty() { "10000" } else { &id };
    let name = clip(
        &crate::speaker::sanitize_display_name(basis.get("selfDisplayName")),
        32,
    );
    let name = if name.is_empty() { "哈基米" } else { &name };
    let parts = chunks(&neutralize(raw), setting("chunkMaxChars", 450, 150, 1000));
    Some(
        parts
            .into_iter()
            .map(|part| {
                json!({"type":"node","data":{
                    "user_id":id,"uin":id,"nickname":name,"name":name,"content":[segment(&part)]
                }})
            })
            .collect(),
    )
}

pub(crate) fn render(key: &str, plan: &Value, basis: &Value) -> Value {
    let Some(messages) = plan["messages"].as_array().filter(|v| !v.is_empty()) else {
        return Value::Null;
    };
    let group = key.starts_with("group:");
    let mut first = vec![];
    if let Some(reply) = plan["replyToMessageId"].as_str() {
        let digits = reply.strip_prefix('-').unwrap_or(reply);
        if digits.is_empty()
            || digits.starts_with('0')
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return Value::Null;
        }
        first.push(json!({"type":"reply","data":{"id":reply}}));
    }
    if let Some(at) = plan["atUserId"].as_str() {
        if !group || at.is_empty() || at.starts_with('0') || !at.bytes().all(|b| b.is_ascii_digit())
        {
            return Value::Null;
        }
        first.push(json!({"type":"at","data":{"qq":at}}));
    }
    let sticker = plan["sticker"]["id"].as_str();
    let pack = sticker.is_none() && group && first.is_empty() && messages.len() == 1;
    let mut bubbles = vec![];
    for (i, message) in messages.iter().enumerate() {
        let Some(s) = message.as_str() else {
            return Value::Null;
        };
        let mut parts = std::mem::take(&mut first);
        if let Some(id) = sticker.filter(|_| i + 1 == messages.len()) {
            let Some(image) = crate::media::stickers::segment(id) else {
                return Value::Null;
            };
            parts.push(image);
        } else {
            parts.push(segment(s));
        }
        bubbles.push(parts);
    }
    let mut out = json!({"bubbles":bubbles});
    if pack {
        if let Some(nodes) = forward(messages[0].as_str().unwrap(), basis) {
            out["forwardNodes"] = nodes.into();
        }
    }
    out
}
