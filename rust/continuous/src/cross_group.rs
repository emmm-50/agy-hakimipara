//! Private-chat summary of explicitly supplied and allowlisted groups only.
use crate::js::{js_to_string, js_trim, js_truthy, num};
use crate::view::sanitize_str;
use crate::PreviewCuts;
use hakimi_bm25::hybrid::{select, Item};
use serde_json::Value;
use std::collections::HashSet;

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

// Never coerce arrays or objects into authorizations.
fn identifier(v: &Value) -> String {
    match v {
        Value::String(_) | Value::Number(_) => js_to_string(v),
        _ => String::new(),
    }
}

fn number(raw: Option<&Value>, fallback: f64) -> f64 {
    let n = num(raw);
    if n.is_nan() || n == 0.0 {
        fallback
    } else {
        n
    }
}

fn compact(raw: &str, limit: usize, cuts: &mut PreviewCuts<'_>) -> String {
    let clean = sanitize_str(raw);
    let one_line = clean
        .split(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if one_line.encode_utf16().count() > limit {
        format!("{}…", cuts.slice(&one_line, limit))
    } else {
        one_line
    }
}

fn activity(ts: f64, now: f64) -> String {
    if ts <= 0.0 {
        return String::new();
    }
    let minutes = ((now - ts) / 60_000.).round().max(0.);
    let hours = (minutes / 60.).round();
    let age = if minutes < 1. {
        "刚刚".to_owned()
    } else if minutes < 60. {
        format!("{minutes}分钟前")
    } else if hours < 48. {
        format!("{hours}小时前")
    } else {
        format!("{}天前", (hours / 24.).round())
    };
    format!(" · 最近活跃 {age}")
}

fn body(msg: &Value) -> &Value {
    if js_truthy(&msg["plain"]) {
        &msg["plain"]
    } else {
        &msg["text"]
    }
}

struct Group<'a> {
    id: &'a str,
    topics: Vec<&'a Value>,
    excerpts: Vec<&'a Value>,
    names: HashSet<String>,
    impressions: &'a Value,
}

fn candidate<'a>(
    entry: &'a Value,
    allowed: &HashSet<String>,
    uid: &str,
    owner: bool,
    index: usize,
) -> Option<(Group<'a>, Item)> {
    let id = entry["key"].as_str()?.strip_prefix("group:")?;
    if !allowed.contains(id) {
        return None;
    }
    let state = &entry["state"];
    let recent: Vec<_> = list(&state["recentMessages"])
        .iter()
        .filter(|m| js_truthy(body(m)))
        .collect();
    let topics: Vec<_> = list(&state["activeTopics"])
        .iter()
        .filter(|t| js_truthy(&t["text"]))
        .collect();
    let mut names = HashSet::new();
    let mut excerpts = Vec::new();
    if owner {
        if recent.is_empty() && topics.is_empty() {
            return None;
        }
        excerpts.extend(recent.iter().copied());
    } else {
        // Only senderId proves participation. Include at most the immediately
        // following bot message for each qualifying message.
        for (i, &msg) in recent.iter().enumerate() {
            if js_truthy(&msg["isSelf"]) || identifier(&msg["senderId"]) != uid {
                continue;
            }
            let sender = js_to_string(&msg["sender"]);
            if !js_trim(&sender).is_empty() {
                names.insert(js_trim(&sender).to_owned());
            }
            excerpts.push(msg);
            if let Some(&reply) = recent.get(i + 1).filter(|m| js_truthy(&m["isSelf"])) {
                excerpts.push(reply);
            }
        }
        if excerpts.is_empty() {
            return None;
        }
    }
    // Rank by the original group corpus, render only the permitted excerpts.
    let mut time = number(recent.last().and_then(|m| m.get("time")), 0.)
        .max(0.)
        .max(number(state.get("lastAiReplyAt"), 0.))
        .max(number(state.get("lastIncomingAt"), 0.));
    let mut text = format!("群{id}");
    for t in &topics {
        time = time.max(number(t.get("lastMentionAt"), 0.));
        text.push(' ');
        text.push_str(&js_to_string(&t["text"]));
    }
    for msg in &recent[recent.len().saturating_sub(8)..] {
        text.push(' ');
        text.push_str(&js_to_string(body(msg)));
    }
    Some((
        Group {
            id,
            topics,
            excerpts,
            names,
            impressions: &state["memberImpressions"],
        },
        Item {
            key: index as u32 + 1,
            pinned: false,
            time,
            text,
        },
    ))
}

fn topics(group: &Group<'_>, query: &str, cuts: &mut PreviewCuts<'_>) -> String {
    let items: Vec<_> = group
        .topics
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let question = t
                .get("pendingQuestion")
                .filter(|v| js_truthy(v))
                .map(js_to_string)
                .unwrap_or_default();
            Item {
                key: i as u32 + 1,
                pinned: false,
                time: number(t.get("lastMentionAt"), 0.),
                text: format!("{} {question}", js_to_string(&t["text"])),
            }
        })
        .collect();
    select(&items, query, 2.)
        .into_iter()
        .map(|i| compact(&js_to_string(&group.topics[i]["text"]), 48, cuts))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("；")
}

fn impressions(group: &Group<'_>, uid: &str, cuts: &mut PreviewCuts<'_>) -> String {
    let Some(map) = group.impressions.as_object() else {
        return String::new();
    };
    let mut matches: Vec<_> = map
        .iter()
        .filter(|(name, _)| name.as_str() == uid || group.names.contains(*name))
        .collect();
    // Object.entries visits integer indexes before insertion-ordered names.
    matches.sort_by_key(|(name, _)| {
        name.parse::<u32>()
            .ok()
            .filter(|n| n.to_string() == **name)
            .unwrap_or(u32::MAX)
    });
    matches
        .into_iter()
        .filter_map(|(name, rec)| {
            let raw = if rec.is_string() {
                rec
            } else if js_truthy(&rec["note"]) {
                &rec["note"]
            } else {
                return None;
            };
            let note = compact(&js_to_string(raw), 60, cuts);
            (!note.is_empty()).then(|| format!("{}({note})", sanitize_str(name)))
        })
        .take(2)
        .collect::<Vec<_>>()
        .join("；")
}

pub(crate) fn injection(input: &Value, query: &str, cuts: &mut PreviewCuts<'_>) -> String {
    let context = &input["context"];
    let Some(uid) = input["key"]
        .as_str()
        .and_then(|s| s.strip_prefix("private:"))
        .filter(|s| digits(s))
    else {
        return String::new();
    };
    if context["privateReadGroupMemory"] == false {
        return String::new();
    }
    let request = &input["contextRequest"];
    let allowed: HashSet<_> = list(&request["allowedGroupIds"])
        .iter()
        .map(identifier)
        .filter(|s| digits(s))
        .collect();
    if allowed.is_empty() {
        return String::new();
    }
    let owner = js_trim(&identifier(&input["ownerQQ"])) == uid;
    let (groups, items): (Vec<_>, Vec<_>) = list(&request["groupEntries"])
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| candidate(entry, &allowed, uid, owner, i))
        .unzip();
    if groups.is_empty() {
        return String::new();
    }
    let group_limit = number(context.get("privateReadGroupMaxGroups"), 3.).clamp(1., 8.);
    let msg_limit = number(context.get("privateReadGroupMaxMessages"), 4.).clamp(1., 8.) as usize;
    let budget = number(context.get("privateReadGroupMaxChars"), 900.).clamp(200., 2500.) as usize;
    let now = num(input.get("now"));
    let query = js_trim(query);
    let mut blocks = Vec::new();
    for i in select(&items, query, group_limit) {
        let group = &groups[i];
        let mut lines = vec![format!("[群 {}{}]", group.id, activity(items[i].time, now))];
        let topic = topics(group, query, cuts);
        if !topic.is_empty() {
            lines.push(format!("  话题：{topic}"));
        }
        if !owner {
            let notes = impressions(group, uid, cuts);
            if !notes.is_empty() {
                lines.push(format!("  群内印象：{notes}"));
            }
        }
        for msg in &group.excerpts[group.excerpts.len().saturating_sub(msg_limit)..] {
            let who = if js_truthy(&msg["isSelf"]) {
                "你(群里)".into()
            } else if js_truthy(&msg["sender"]) {
                compact(&js_to_string(&msg["sender"]), 18, cuts)
            } else {
                "群友".into()
            };
            let text = compact(&js_to_string(body(msg)), 64, cuts);
            if !text.is_empty() {
                lines.push(format!("  - {who}：{text}"));
            }
        }
        if lines.len() > 1 {
            blocks.push(lines.join("\n"));
        }
    }
    if blocks.is_empty() {
        return String::new();
    }
    let header = if owner {
        "【跨群近期记忆（主人视野 · 以下是你在各群刚聊过的内容与话题，和私聊共用同一颗脑子）】"
    } else {
        "【共同群聊记忆（你与对方在共同群里的近期互动与印象；绝不提及对方不在的其他群）】"
    };
    let joined = format!("{header}\n{}", blocks.join("\n"));
    if joined.encode_utf16().count() > budget {
        format!("{}…", cuts.slice(&joined, budget - 1))
    } else {
        joined
    }
}
