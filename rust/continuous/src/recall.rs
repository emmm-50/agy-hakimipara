//! Local conversation memory. Only caller-supplied candidates enter ranking.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, safe_seq_i64, JsKey};
use crate::view::sanitize_str;
use crate::PreviewCuts;
use hakimi_bm25::hybrid::{select, Item};
use serde_json::Value;
use std::collections::HashSet;

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> String {
    if js_truthy(value) {
        js_to_string(value)
    } else {
        String::new()
    }
}

pub(crate) fn context_query(st: &Value, trigger_seq: i64, cuts: &mut PreviewCuts<'_>) -> String {
    let unread = list(&st["unread"]);
    let recent = list(&st["recentMessages"]);
    let trigger = unread
        .iter()
        .chain(recent)
        .find(|m| safe_seq_i64(m.get("seq")) == Some(trigger_seq));
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    for msg in trigger
        .into_iter()
        .chain(recent.iter().rev().take(8))
        .chain(unread.iter().rev().take(8))
    {
        if !js_truthy(msg) || js_truthy(&msg["isSelf"]) {
            continue;
        }
        // Unsequenced JSON objects have distinct identities, even with identical text.
        if !msg["seq"].is_null()
            && JsKey::from_value(&msg["seq"]).is_some_and(|key| !seen.insert(key))
        {
            continue;
        }
        let sender = cuts.slice(&text(&msg["sender"]), 40);
        let body = if js_truthy(&msg["plain"]) {
            &msg["plain"]
        } else {
            &msg["text"]
        };
        parts.push(format!("{sender} {}", cuts.slice(&text(body), 160)));
    }
    js_trim(&cuts.slice(&parts.join(" "), 600)).to_owned()
}

fn ranked<T>(
    rows: &[T],
    query: &str,
    limit: usize,
    fields: impl Fn(&T) -> (String, bool, f64),
) -> Vec<usize> {
    let items: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let (text, pinned, time) = fields(row);
            Item {
                key: (i + 1) as u32,
                text,
                pinned,
                time,
            }
        })
        .collect();
    select(&items, query, limit as f64)
}

fn number(value: &Value) -> f64 {
    let n = js_to_number(value);
    if n.is_nan() || n == 0.0 {
        0.0
    } else {
        n
    }
}

pub(crate) fn format_memory(
    st: &Value,
    query: &str,
    now: i64,
    cuts: &mut PreviewCuts<'_>,
) -> String {
    let fallback;
    let query = if query.is_empty() {
        fallback = context_query(st, 0, cuts);
        &fallback
    } else {
        query
    };
    let query = js_trim(query);
    let now = now as f64;
    let mut lines = Vec::new();
    for (field, extra, heading) in [
        ("activeTopics", "pendingQuestion", "【进行中的话题】"),
        ("pendingThoughts", "motivation", "【你想说但还没说的】"),
    ] {
        let topics = field == "activeTopics";
        let rows: Vec<_> = list(&st[field])
            .iter()
            .filter(|t| {
                js_truthy(&t["text"])
                    && (topics
                        || !js_truthy(&t["expiresAt"])
                        || now < js_to_number(&t["expiresAt"]))
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        lines.push(heading.to_owned());
        let picked = ranked(&rows, query, 8, |t| {
            let time = if topics {
                number(&t["lastMentionAt"])
            } else {
                js_to_number(&t["createdAt"])
            };
            (
                format!("{} {}", text(&t["text"]), text(&t[extra])),
                false,
                time,
            )
        });
        for i in picked {
            let t = rows[i];
            let mut line = format!("- {}", cuts.slice(&sanitize_str(&text(&t["text"])), 120));
            if topics {
                let elapsed = if js_truthy(&t["lastMentionAt"]) {
                    now - js_to_number(&t["lastMentionAt"])
                } else {
                    0.0
                };
                if elapsed > 7_200_000.0 {
                    line.push_str("（已搁置）");
                }
                let minutes = (elapsed / 60_000.0).round();
                if minutes > 0.0 {
                    line.push_str(&format!("（{minutes}分钟前）"));
                } else {
                    line.push_str("（刚刚）");
                }
            }
            if js_truthy(&t[extra]) {
                let note = cuts.slice(
                    &sanitize_str(&text(&t[extra])),
                    if topics { 80 } else { 64 },
                );
                if topics {
                    line.push_str("；待追问：");
                    line.push_str(&note);
                } else {
                    line.push_str(&format!("（{note}）"));
                }
            }
            lines.push(line);
        }
    }

    if let Some(impressions) = st["memberImpressions"]
        .as_object()
        .filter(|v| !v.is_empty())
    {
        let active: HashSet<_> = list(&st["unread"])
            .iter()
            .chain(list(&st["recentMessages"]).iter().rev().take(6))
            .map(|m| js_trim(&text(&m["sender"])).to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let mut rows: Vec<_> = impressions.iter().collect();
        // JS Object.keys enumerates array indices first, then other keys in insertion order.
        rows.sort_by_key(|(name, _)| {
            name.parse::<u32>()
                .ok()
                .filter(|id| id.to_string() == **name)
                .unwrap_or(u32::MAX)
        });
        let traits = |im: &Value| {
            list(&im["traits"])
                .iter()
                .map(js_to_string)
                .collect::<Vec<_>>()
        };
        let picked = ranked(&rows, query, 10, |(name, im)| {
            let time = if js_truthy(&im["updatedAt"]) {
                &im["updatedAt"]
            } else {
                &im["interactionCount"]
            };
            (
                format!("{name} {}", traits(im).join(" ")),
                active.contains(*name),
                js_to_number(time),
            )
        });
        lines.push("【对群友的印象】".into());
        for i in picked {
            let (name, im) = rows[i];
            let name = cuts.slice(&sanitize_str(name), 40);
            let traits = traits(im);
            let description = if traits.is_empty() {
                "暂无记录".into()
            } else {
                cuts.slice(&sanitize_str(&traits.join("、")), 100)
            };
            let count = number(&im["interactionCount"]);
            lines.push(format!("- {name}：{description}（互动 {count} 次）"));
        }
    }
    cuts.slice(&lines.join("\n"), 1500)
}
