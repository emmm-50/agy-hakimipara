//! Volatile bytes and URLs for approved media reads. The session owner receives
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
        .is_some_and(|s| s.starts_with("base64://") || s.starts_with("data:"))
}

// Match segments::media so an unrelated document cannot shift the indices
// used by the host's visible read plan.
pub(super) fn kind(part: &Value) -> Option<&'static str> {
    Some(match part["type"].as_str()? {
        "face" | "mface" | "image" => "images",
        "record" => "audio",
        "video" => "video",
        "file" => {
            let d = &part["data"];
            let name = d["name"].as_str().or_else(|| d["file"].as_str())?;
            match name
                .trim()
                .rsplit_once('.')?
                .1
                .to_ascii_lowercase()
                .as_str()
            {
                "mp4" | "mov" | "avi" | "mkv" | "webm" => "video",
                "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "amr" => "audio",
                _ => return None,
            }
        }
        _ => return None,
    })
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
            let category = kind(part);
            if category.is_some() {
                index += 1
            } else if part["type"] != "file" {
                continue;
            }
            let is_file = part["type"] == "file";
            let d = &part["data"];
            if !d.is_object() {
                continue;
            }
            let inline = d.get("base64").is_some() || encoded(&d["file"]) || encoded(&d["url"]);
            let remote = ["url", "file"]
                .into_iter()
                .any(|k| d[k].as_str().is_some_and(|s| s.starts_with("https://")));
            if !inline && !remote {
                continue;
            }
            seen = true;
            // Preserve only the segment fields consumed by the reader. In
            // particular no user-supplied path can later become a local file.
            let mut raw = json!({});
            for k in ["base64", "file", "url"] {
                if let Some(v) = d[k].as_str().filter(|v| {
                    v.len() <= 6 * 1024 * 1024
                        && (k == "base64" || encoded(&d[k]) || v.starts_with("https://"))
                }) {
                    raw[k] = v.into();
                }
            }
            if index <= 8 && category.is_some() && !raw.as_object().unwrap().is_empty() {
                entries.push(json!({"index":index,"kind":category,"type":part["type"],"data":raw}));
            }
            let obj = part["data"].as_object_mut()?;
            obj.remove("base64");
            obj.remove("file");
            obj.remove("url");
            obj.remove("summary");
            if let Some(k) = category {
                let placeholder = match (is_file, k) {
                    (true, "audio") => "inline.mp3",
                    (true, "video") => "inline.mp4",
                    _ => "inline",
                };
                obj.insert("file".into(), placeholder.into());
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
                .flat_map(|v| {
                    ["file", "url", "base64"]
                        .into_iter()
                        .filter_map(move |k| v["data"][k].as_str())
                })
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

pub(super) fn entries(owner: &Shared, plan: &Value) -> Option<Vec<Value>> {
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
    let matches: Vec<_> = entry
        .data
        .entries
        .iter()
        .filter(|v| v["kind"] == plan["kind"] && rows.iter().any(|r| r["index"] == v["index"]))
        .cloned()
        .collect();
    (!matches.is_empty()).then_some(matches)
}
