//! Session-local maintenance. The staged caller binds the key and turn and
//! intersects current tool permissions with the prepared turn's permissions.
use crate::js::{js_to_string, js_trim, js_truthy, num, num_json};
use crate::session_memory::{cap, clean, clip};
use crate::{context, recall, session_store, view::sanitize_str, PreviewCuts};
use serde_json::{json, Value};

fn text(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else {
        js_trim(&js_to_string(v)).to_owned()
    }
}

fn invalid(name: &str) -> bool {
    matches!(name, "" | "__proto__" | "constructor" | "prototype")
}

fn edit(input: &mut Value, category: &str, remove: bool, now: f64) -> Result<(), &'static str> {
    let target = text(&input["target"]);
    let old = text(&input[if remove { "content" } else { "oldContent" }]);
    let new = input.get("newContent").filter(|v| !v.is_null()).map(text);
    let extra = input["newExtra"].clone();
    let st = &mut input["st"];
    if category == "memberImpression" {
        if invalid(&target) {
            return Err("invalid_target");
        }
        let map = st["memberImpressions"].as_object_mut();
        if remove {
            if let Some(map) = map {
                map.shift_remove(&target);
            }
        } else {
            let map = map.ok_or("memory_not_found")?;
            let item = map
                .get_mut(&target)
                .filter(|v| v.is_object())
                .ok_or("memory_not_found")?;
            let name = text(&extra["target"]);
            let name = clip(if name.is_empty() { &target } else { &name }, 64);
            if invalid(&name) {
                return Err("invalid_target");
            }
            if let Some(new) = new {
                item["traits"] = new
                    .split([',', '，', '、'])
                    .map(js_trim)
                    .filter(|s| !s.is_empty())
                    .take(20)
                    .collect::<Vec<_>>()
                    .into();
            }
            if let Some(n) = extra.get("interactionCount") {
                item["interactionCount"] = num_json(num(Some(n)).max(0.));
            }
            if name != target {
                let item = map.shift_remove(&target).unwrap();
                map.insert(name, item);
            }
            cap(map);
        }
    } else {
        if old.is_empty() {
            return Err("invalid_memory");
        }
        let topic = category == "activeTopic";
        let rows = st[if topic {
            "activeTopics"
        } else {
            "pendingThoughts"
        }]
        .as_array_mut();
        let matches = |v: &Value| !v["text"].is_null() && js_to_string(&v["text"]) == old;
        if remove {
            if let Some(rows) = rows {
                rows.retain(|v| !matches(v));
            }
        } else {
            let item = rows
                .and_then(|rows| rows.iter_mut().find(|v| matches(v)))
                .ok_or("memory_not_found")?;
            if let Some(new) = new {
                item["text"] = clip(&new, 200).into();
            }
            if topic {
                if let Some(q) = extra.get("pendingQuestion") {
                    item["pendingQuestion"] = clip(&text(q), 200).into();
                }
                if let Some(names) = extra["participants"].as_array() {
                    item["participants"] =
                        names.iter().take(10).map(text).collect::<Vec<_>>().into();
                }
            } else {
                if let Some(m) = extra.get("motivation") {
                    item["motivation"] = clip(&text(m), 50).into();
                }
                if let Some(ttl) = extra.get("expiresAtMs") {
                    item["expiresAt"] = num_json(now + num(Some(ttl)).max(0.));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn run(op: &str, input: &mut Value) -> (Value, Vec<(char, u16)>) {
    let fail = |e: &str| (json!({"ok":false,"error":e}), vec![]);
    let permission = match op {
        "getMemory" => "canReadMemory",
        "updateMemory" => "canUpdateMemory",
        "removeMemory" | "clearMemory" => "canRemoveMemory",
        _ => return fail("tool_denied"),
    };
    if input[permission] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || js_truthy(&input["paused"])
    {
        return fail("tool_denied");
    }
    let read = op == "getMemory";
    let clear = op == "clearMemory";
    let category = text(&input["category"]);
    if !(matches!(
        category.as_str(),
        "activeTopic" | "pendingThought" | "memberImpression"
    ) || (read || clear) && category.is_empty())
    {
        return fail("invalid_memory");
    }
    let now = num(input.get("now"));
    clean(&mut input["st"], now);
    if clear {
        for (kind, field) in [
            ("activeTopic", "activeTopics"),
            ("pendingThought", "pendingThoughts"),
            ("memberImpression", "memberImpressions"),
        ] {
            if category.is_empty() || category == kind {
                input["st"][field] = if kind == "memberImpression" {
                    json!({})
                } else {
                    json!([])
                };
            }
        }
    } else if !read {
        if let Err(e) = edit(input, &category, op == "removeMemory", now) {
            return fail(e);
        }
        clean(&mut input["st"], now);
    }
    // Only expose memory fields, never the ranking context or opaque seed metadata.
    let filtered = context::authorized_input(input);
    let mut raw = json!({});
    session_store::memories(&filtered["st"], &mut raw);
    raw.as_object_mut().unwrap().remove("speakerActivity");
    if read {
        for (kind, field) in [
            ("activeTopic", "activeTopics"),
            ("pendingThought", "pendingThoughts"),
        ] {
            if !category.is_empty() && category != kind {
                raw[field] = json!([]);
            } else if let Some(rows) = raw[field].as_array_mut() {
                rows.drain(..rows.len().saturating_sub(20));
            }
        }
        if !category.is_empty() && category != "memberImpression" {
            raw["memberImpressions"] = json!({});
        }
    }
    let mut cuts = PreviewCuts::new(input);
    let mut ranked = raw.clone();
    for k in ["unread", "recentMessages"] {
        ranked[k] = filtered["st"][k].clone();
    }
    let memory = sanitize_str(&recall::format_memory(&ranked, "", now as i64, &mut cuts));
    let mut out = json!({"ok":true,"key":input["key"],"category":category});
    if clear && category.is_empty() {
        out["category"] = "all".into();
    }
    if read {
        out["raw"] = raw;
        out["formatted"] = memory.into();
    } else {
        out["memory"] = memory.into();
    }
    (out, cuts.escapes)
}
