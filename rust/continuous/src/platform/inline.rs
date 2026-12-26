//! Volatile bytes for approved local media reads. The session owner receives
//! only an opaque placeholder. A failed or duplicate enqueue cannot seed it.
use super::*;
use std::collections::VecDeque;

pub(crate) struct Inline {
    message_id: String,
    entries: Vec<Value>,
}
struct Entry {
    key: String,
    seq: i64,
    created: Instant,
    data: Inline,
    bytes: usize,
}
#[derive(Default)]
pub(super) struct Store {
    queue: VecDeque<Entry>,
    bytes: usize,
}
fn id(v: &Value) -> Option<String> {
    v.as_i64()
        .map(|n| n.to_string())
        .or_else(|| v.as_str().map(str::to_owned))
}
fn encoded(s: &Value) -> bool {
    s.as_str()
        .is_some_and(|s| s.starts_with("base64://") || s.starts_with("data:image/"))
}

impl Platform {
    pub(crate) fn stage_inline(&self, req: &mut Value) -> Option<Inline> {
        if req["op"] != "message" {
            return None;
        }
        let event = &mut req["event"];
        let message_id = id(&event["message_id"]);
        let mut entries = vec![];
        let mut index = 0;
        let mut seen = false;
        for part in event["message"].as_array_mut().into_iter().flatten() {
            let kind = part["type"].as_str().unwrap_or_default();
            if !matches!(
                kind,
                "image" | "mface" | "face" | "file" | "video" | "record"
            ) {
                continue;
            }
            index += 1;
            let picture = matches!(kind, "image" | "mface");
            let sticker = kind == "mface";
            let audio = matches!(kind, "record" | "file");
            let data = &mut part["data"];
            if !data.is_object() {
                continue;
            }
            let inline =
                data.get("base64").is_some() || encoded(&data["file"]) || encoded(&data["url"]);
            if !inline {
                continue;
            }
            seen = true;
            let obj = data.as_object_mut()?;
            let supplied = obj
                .remove("base64")
                .or_else(|| obj.remove("file").filter(encoded))
                .or_else(|| obj.remove("url").filter(encoded));
            obj.remove("file");
            obj.remove("url");
            obj.remove("summary");
            if audio && index <= 8 {
                if let Some(raw) = supplied
                    .as_ref()
                    .and_then(Value::as_str)
                    .filter(|s| s.len() <= 6 * 1024 * 1024)
                {
                    obj.insert("file".into(), "inline".into());
                    entries.push(json!({"index":index,"audio":true,"data":raw}));
                }
            }
            if picture && index <= 8 && entries.len() < 5 {
                if let Some(raw) = supplied {
                    if let Some(pic) = picture::extract(&json!({"base64":raw}), index, sticker) {
                        obj.insert("file".into(), "inline".into());
                        entries.push(pic);
                    }
                }
            }
        }
        if seen {
            event.as_object_mut()?.remove("raw_message");
        }
        Some(Inline {
            message_id: message_id?,
            entries,
        })
    }

    pub(crate) fn commit_inline(&self, inline: Option<Inline>, result: &str) {
        let Some(data) = inline else {
            return;
        };
        let Ok(status) = serde_json::from_str::<Value>(result) else {
            return;
        };
        if status["stored"] != true {
            return;
        }
        let (Some(seq), Some(key)) = (
            status["receipt"]["lastUnreadSeq"].as_i64(),
            status["key"].as_str(),
        ) else {
            return;
        };
        let Ok(mut store) = self.shared.inline.lock() else {
            return;
        };
        store.queue.retain(|entry| {
            entry.created.elapsed() < Duration::from_secs(180)
                && !(entry.key == key && entry.data.message_id == data.message_id)
        });
        if !data.entries.is_empty() {
            let bytes = data
                .entries
                .iter()
                .filter_map(|v| v["data"].as_str())
                .map(str::len)
                .sum();
            store.queue.push_back(Entry {
                key: key.to_owned(),
                seq,
                created: Instant::now(),
                data,
                bytes,
            });
        }
        store.bytes = store.queue.iter().map(|entry| entry.bytes).sum();
        while store.bytes > 8 * 1024 * 1024 || store.queue.len() > 64 {
            if let Some(old) = store.queue.pop_front() {
                store.bytes -= old.bytes;
            } else {
                break;
            }
        }
    }
}

pub(super) fn images(owner: &Shared, plan: &Value) -> Option<Value> {
    let key = plan["key"].as_str()?;
    let mid = id(&plan["messageId"])?;
    let rows = plan["visible"].as_array()?;
    let seq = rows.first()?["seq"].as_i64()?;
    let store = owner.inline.lock().ok()?;
    let entry = store.queue.iter().find(|e| {
        e.key == key
            && e.seq == seq
            && e.data.message_id == mid
            && e.created.elapsed() < Duration::from_secs(180)
    })?;
    let pics: Vec<_> = entry
        .data
        .entries
        .iter()
        .filter(|pic| {
            (pic["audio"] == true) == (plan["kind"] == "audio")
                && rows.iter().any(|r| r["index"] == pic["index"])
        })
        .collect();
    (!pics.is_empty()).then(|| json!({"ok":true,"images":pics}))
}
