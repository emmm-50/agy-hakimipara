mod builtin;
use super::*;
pub(crate) use builtin::{lookup, segment};
pub(super) fn image(input: &Value, basis: &Value) -> Value {
    builtin::image(input, basis)
}
use crate::facts::bounded;
use crate::session_memory::clip;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

fn label(v: &Value, max: usize) -> String {
    let s = text(v).split_whitespace().collect::<Vec<_>>().join(" ");
    let clean: String = s
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{feff}'))
        .collect();
    clip(clean.trim(), max)
}

fn id_field(v: &Value) -> Option<String> {
    let s = reference(v);
    let (local, body) = s
        .strip_prefix("local:")
        .map_or((false, s.as_str()), |v| (true, v));
    (!body.is_empty()
        && body.len() <= 200
        && !body.starts_with('/')
        && !body.contains("..")
        && body
            .chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c) || (local && c == '/')))
    .then_some(s)
}

// Project visible fields before matching, so hit counts cannot reveal other
// sessions' notes. Library URLs, paths and lastContext are never returned.
pub(crate) fn entry(e: &Value, key: &str, include_builtin: bool) -> Option<Value> {
    let id = ["id", "emoji_id", "resId"]
        .iter()
        .find_map(|k| id_field(&e[k]))?;
    let builtin = e["builtin"].as_bool().unwrap_or_else(|| {
        let lower = id.to_ascii_lowercase();
        ["local:hakimi/", "local:gemini-neko/", "local:gemini-flash/"]
            .iter()
            .any(|s| lower.starts_with(s))
    });
    if builtin && !include_builtin {
        return None;
    }
    let visible = match e.get("noteScope") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => {
            matches!(s.trim(), "" | "global")
                || crate::sessions::canonical(s).as_deref() == Some(key)
        }
        _ => false,
    };
    let tags: Vec<_> = e["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| visible)
        .map(|s| label(s, 24))
        .filter(|s| !s.is_empty())
        .take(20)
        .collect();
    let note = |k: &str| {
        if visible {
            label(&e[k], 200)
        } else {
            String::new()
        }
    };
    let source = match e["source"].as_str() {
        Some(s @ ("manual" | "ai")) => s,
        _ => "qq",
    };
    let res = id_field(&e["resId"])
        .or_else(|| id_field(&e["emoji_id"]))
        .unwrap_or_else(|| id.clone());
    let md5 = text(&e["md5"]);
    let md5 = if md5.len() <= 32 && md5.bytes().all(|b| b.is_ascii_hexdigit()) {
        md5.to_ascii_uppercase()
    } else {
        String::new()
    };
    Some(
        json!({"id":id,"resId":res,"md5":md5,"desc":label(&e["desc"],200),"localNote":note("localNote"),"usage":note("usage"),
        "tags":tags,"source":source,"useCount":e["useCount"].as_i64().unwrap_or_default().max(0),"lastUsedAt":e["lastUsedAt"].as_i64().unwrap_or_default()}),
    )
}

fn interleave(items: &mut [Value]) {
    let mut packs = vec![
        "gemini-neko".to_owned(),
        "hakimi".into(),
        "gemini-flash".into(),
        "qq".into(),
    ];
    let mut counts = vec![0; packs.len()];
    let mut ordering = Vec::with_capacity(items.len());
    for item in items.iter() {
        let uses = item["useCount"].as_i64().unwrap_or_default();
        if uses > 0 {
            ordering.push((-uses, 0, 0));
            continue;
        }
        let pack = match text(&item["id"]).strip_prefix("local:") {
            Some(path) => path.split_once('/').map_or("local", |(p, _)| p),
            None if item["source"] == "qq" => "qq",
            _ => "other",
        };
        let idx = packs.iter().position(|p| p == pack).unwrap_or_else(|| {
            packs.push(pack.to_owned());
            counts.push(0);
            packs.len() - 1
        });
        ordering.push((0, counts[idx], idx));
        counts[idx] += 1;
    }
    let mut ranked: Vec<_> = ordering
        .into_iter()
        .zip(items.iter_mut().map(Value::take))
        .collect();
    ranked.sort_by_key(|(key, _)| *key);
    for (out, (_, v)) in items.iter_mut().zip(ranked) {
        *out = v;
    }
}

pub(super) fn list(input: &Value, basis: &Value) -> Value {
    if input["refresh"] == true {
        return json!({"ok":false,"error":"refresh_unavailable"});
    }
    let query = text(&input["query"]).to_lowercase();
    let cfg = &basis["stickerConfig"];
    let max = bounded(&cfg["maxListCount"], 250, 1, 500);
    let count = bounded(
        input.get("count").unwrap_or(&input["limit"]),
        if query.is_empty() { 30 } else { 20 },
        1,
        max,
    ) as usize;
    let mut items: Vec<_> = basis["stickerEntries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            entry(
                v,
                text(&input["key"]),
                cfg["includeBuiltinStickers"] != false,
            )
        })
        .collect();
    if builtin::enabled(basis) {
        items.retain(|v| !text(&v["id"]).starts_with("local:"));
        items.extend_from_slice(builtin::entries());
    }
    let total = items.len();
    if query.is_empty() {
        interleave(&mut items);
    } else {
        items.retain(|v| {
            ["desc", "localNote", "usage", "id", "resId", "md5"]
                .iter()
                .map(|k| text(&v[k]))
                .chain(v["tags"].as_array().into_iter().flatten().map(text))
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .contains(&query)
        });
    }
    let matched = items.len();
    items.truncate(count);
    json!({"ok":true,"key":input["key"],"total":total,"matched":matched,"truncated":matched>count,"stickers":items,"fromCache":true})
}

pub(crate) fn gate(input: &Value, basis: &mut Value) -> Value {
    let now = input["now"].as_i64().unwrap_or_default();
    let probability = (basis["stickerConfig"]["sendProbability"]
        .as_f64()
        .unwrap_or(1.)
        .clamp(0., 1.)
        * 10_000.)
        .round()
        / 10_000.;
    let prev = &basis["_stickerTurnRoll"];
    let reuse = prev["probability"].as_f64() == Some(probability)
        && prev["at"]
            .as_i64()
            .is_some_and(|at| (0..45_000).contains(&now.saturating_sub(at)));
    let rolled = !reuse && probability > 0. && probability < 1.;
    let allowed = if reuse {
        prev["allowed"] == true
    } else if !rolled {
        probability >= 1.
    } else {
        let roll = basis["stickerRoll"]
            .as_f64()
            .filter(|r| (0.0..1.).contains(r))
            .unwrap_or_else(|| {
                let n = RandomState::new().hash_one(now) >> 11;
                n as f64 / (1u64 << 53) as f64
            });
        roll < probability
    };
    if !reuse {
        basis["_stickerTurnRoll"] = json!({"at":now,"probability":probability,"allowed":allowed});
    }
    json!({"ok":true,"allowed":allowed,"probability":probability,"rolledNow":rolled})
}
