//! Replay the same turn events accepted by src/turn-collector.js.
use crate::js::{js_trim, JsKey};
use hakimi_bm25::turn::TurnCollector;
use serde_json::Value;
use std::collections::HashMap;

/// Return the last ended turn. A tool clears the answer, not the accumulated text.
pub fn collect(events: &Value) -> (bool, String) {
    let mut collector = TurnCollector::new();
    let mut ids = HashMap::new();
    let mut last = (false, String::new());
    for event in events.as_array().into_iter().flatten() {
        let data = &event["data"];
        let Some(key) = data.get("turn").and_then(JsKey::from_value) else {
            continue;
        };
        let kind = event["type"].as_str();
        if kind == Some("turn/start") {
            // A JS Map distinguishes strings from numeric turn IDs.
            let next = ids.len() as u32;
            collector.start(*ids.entry(key).or_insert(next));
            continue;
        }
        let Some(&id) = ids.get(&key) else { continue };
        match kind {
            Some("tool/call" | "tool/result") => collector.on_tool(id),
            Some("assistant/message") if collector.has(id) => {
                let mut text = String::new();
                if let Some(blocks) = data["message"]["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "text" {
                            if let Some(s) = block["text"].as_str() {
                                text.push_str(s);
                            }
                        }
                    }
                }
                let units: Vec<_> = text.encode_utf16().collect();
                collector.on_message(id, &units, !js_trim(&text).is_empty());
            }
            Some("turn/end") => {
                if let Some(done) = collector.end(id) {
                    last = (
                        data["reason"]["kind"] == "completed",
                        String::from_utf16_lossy(&done.final_text),
                    );
                }
            }
            _ => {}
        }
    }
    last
}
