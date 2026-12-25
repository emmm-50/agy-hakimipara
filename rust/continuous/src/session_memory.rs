//! Session-local part of qq_memory_append. No L1 writes or embeddings.
use crate::js::{js_to_string, js_trim, js_truthy, num, num_json};
use crate::{context, recall, view::sanitize_str, PreviewCuts};
use serde_json::{json, Value};

pub(crate) fn clip(text: &str, max: usize) -> String {
    let mut remaining = max;
    for (at, ch) in text.char_indices() {
        if ch.len_utf16() > remaining {
            return text[..at].to_owned();
        }
        remaining -= ch.len_utf16();
    }
    text.to_owned()
}

pub(crate) fn clean(st: &mut Value, now: f64) {
    if let Some(items) = st["pendingThoughts"].as_array_mut() {
        items.retain(|v| {
            js_truthy(v) && (!js_truthy(&v["expiresAt"]) || now < num(v.get("expiresAt")))
        });
    }
    if let Some(items) = st["activeTopics"].as_array_mut() {
        items.retain(|v| {
            js_truthy(v)
                && (!js_truthy(&v["lastMentionAt"])
                    || now - num(v.get("lastMentionAt")) < 86_400_000.)
        });
    }
}

fn topic(item: &mut Value, extra: &Value, now: f64, existing: bool) {
    item["lastMentionAt"] = num_json(now);
    if let Some(participants) = extra["participants"].as_array() {
        let mut people = Vec::new();
        for person in item["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(participants)
        {
            let name = js_to_string(person);
            if !existing || !people.contains(&name) {
                people.push(name);
            }
            if people.len() == 10 {
                break;
            }
        }
        item["participants"] = people.into();
    }
    if js_truthy(&extra["pendingQuestion"]) {
        item["pendingQuestion"] = clip(&js_to_string(&extra["pendingQuestion"]), 200).into();
    }
}

fn thought(item: &mut Value, extra: &Value, now: f64) {
    let ttl = num(extra.get("expiresAtMs"));
    item["createdAt"] = num_json(now);
    item["expiresAt"] = num_json(
        now + if ttl.is_nan() || ttl == 0. {
            7_200_000.
        } else {
            ttl
        },
    );
    if js_truthy(&extra["motivation"]) {
        item["motivation"] = clip(&js_to_string(&extra["motivation"]), 50).into();
    }
}

fn remember(st: &mut Value, category: &str, text: &str, extra: &Value, now: f64) {
    let active = category == "activeTopic";
    let slot = &mut st[if active {
        "activeTopics"
    } else {
        "pendingThoughts"
    }];
    if !slot.is_array() {
        *slot = json!([]);
    }
    let rows = slot.as_array_mut().unwrap();
    let index = rows.iter().position(|v| v["text"] == text);
    let i = index.unwrap_or_else(|| {
        let text = clip(text, 200);
        rows.push(if active {
            json!({"text":text,"participants":[],"pendingQuestion":""})
        } else {
            json!({"text":text,"motivation":"curiosity"})
        });
        rows.len() - 1
    });
    if active {
        topic(&mut rows[i], extra, now, index.is_some());
    } else {
        thought(&mut rows[i], extra, now);
    }
    rows.drain(..rows.len().saturating_sub(20));
}

fn impression(st: &mut Value, target: &str, text: &str, now: f64) {
    if !st["memberImpressions"].is_object() {
        st["memberImpressions"] = json!({});
    }
    let map = st["memberImpressions"].as_object_mut().unwrap();
    let old = map.get(target).unwrap_or(&Value::Null);
    let mut traits: Vec<_> = old["traits"]
        .as_array()
        .into_iter()
        .flatten()
        .take(10)
        .cloned()
        .collect();
    let value = Value::from(clip(text, 50));
    if !traits.contains(&value) {
        traits.push(value);
    }
    let count = num(old.get("interactionCount"));
    let count = if count.is_nan() { 0. } else { count };
    map.insert(
        target.to_owned(),
        json!({"traits":traits,"interactionCount":num_json(count+1.),"lastSeenAt":num_json(now)}),
    );
    cap(map);
}

pub(crate) fn cap(map: &mut serde_json::Map<String, Value>) {
    if map.len() > 50 {
        let mut oldest: Vec<_> = map
            .iter()
            .map(|(k, v)| (k.clone(), num(v.get("lastSeenAt")) as i64))
            .collect();
        oldest.sort_by_key(|(_, ts)| *ts);
        for (name, _) in oldest.iter().take(map.len() - 50) {
            map.shift_remove(name);
        }
    }
}

pub(crate) fn append(input: &mut Value) -> (Value, Vec<(char, u16)>) {
    let fail = |e: &str| (json!({"ok":false,"error":e}), vec![]);
    if input["canAppendMemory"] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || js_truthy(&input["paused"])
    {
        return fail("tool_denied");
    }
    let category = js_trim(input["category"].as_str().unwrap_or("")).to_owned();
    let text = js_trim(input["content"].as_str().unwrap_or("")).to_owned();
    if text.is_empty()
        || !matches!(
            category.as_str(),
            "activeTopic" | "pendingThought" | "memberImpression"
        )
    {
        return fail("invalid_memory");
    }
    let now = num(input.get("now"));
    let extra = input["extra"].clone();
    let target = js_trim(extra["target"].as_str().unwrap_or(""));
    if category == "memberImpression"
        && matches!(target, "" | "__proto__" | "constructor" | "prototype")
    {
        return fail("invalid_target");
    }
    let st = &mut input["st"];
    clean(st, now);
    if category == "memberImpression" {
        impression(st, target, &text, now);
    } else {
        remember(st, &category, &text, &extra, now);
    }
    let filtered = context::authorized_input(input);
    let mut cuts = PreviewCuts::new(input);
    let memory = recall::format_memory(&filtered["st"], "", now as i64, &mut cuts);
    (
        json!({"ok":true,"key":input["key"],"category":category,"content":sanitize_str(&text),"memory":sanitize_str(&memory)}),
        cuts.escapes,
    )
}
