//! Bounded, deterministic suggestions from this scope's own human messages.
//! Do not infer a definition or promote unreviewed text into prompt memory.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn usable(raw: &str) -> bool {
    !raw.starts_with(['[', '{', '/'])
        && !raw.contains(['@', '<', '>'])
        && !raw.contains("://")
        && !raw.contains("[CQ:")
        && !raw.contains("【")
        && !crate::content_guard::sensitive(raw)
        && !raw
            .split(|ch: char| !ch.is_ascii_digit())
            .any(|n| n.len() >= 5)
}
fn tokens(raw: &str, style: bool) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    for piece in
        raw.split(|c: char| c.is_whitespace() || "，。？！、；：,.?!;:（）()“”「」…～~".contains(c))
    {
        let len = piece.chars().count();
        if !(2..=if style { 20 } else { 10 }).contains(&len)
            || !piece.chars().any(|c| c.is_alphabetic())
        {
            continue;
        }
        if !style
            && matches!(
                piece,
                "你好"
                    | "大家"
                    | "好的"
                    | "这个"
                    | "那个"
                    | "谢谢"
                    | "知道了"
                    | "哈哈"
                    | "可以"
                    | "什么"
            )
        {
            continue;
        }
        words.insert(piece.into());
    }
    words
}

pub(super) fn run(
    db: &Connection,
    scope: &str,
    style: bool,
    now: i64,
    cfg: &Value,
    automatic: bool,
) -> Result<Value> {
    let previous = get(db, scope, style, "window")?;
    let last = previous["id"].as_i64().unwrap_or(0);
    let since = previous["at"].as_i64().unwrap_or(0);
    if automatic
        && since > 0
        && now.saturating_sub(since)
            < bounded(&cfg["extractCooldownMs"], 1_800_000, 1000, 86_400_000)
    {
        return Ok(json!({"ok":true,"added":[]}));
    }
    let limit = if style {
        40
    } else {
        bounded(&cfg["extractMinMessages"], 30, 3, 200).max(40)
    };
    let mut stmt=db.prepare("SELECT id,text,user_id FROM raw_events WHERE scope=?1 AND is_self=0 AND id>?2 ORDER BY id DESC LIMIT ?3")?;
    let rows = stmt
        .query_map(params![scope, last, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;
    if automatic && rows.len() < bounded(&cfg["extractMinMessages"], 30, 3, 200) as usize {
        return Ok(json!({"ok":true,"added":[]}));
    }
    let Some((newest, ..)) = rows.first() else {
        return Ok(error("no_new_messages"));
    };
    let mut frequencies = BTreeMap::<String, (usize, BTreeSet<&str>)>::new();
    let mut usable_count = 0;
    for (_, raw, user) in &rows {
        let line = raw.trim();
        if !usable(line) {
            continue;
        }
        usable_count += 1;
        for word in tokens(line, style) {
            let (n, senders) = frequencies.entry(word).or_default();
            *n += 1;
            if !user.is_empty() {
                senders.insert(user);
            }
        }
    }
    if usable_count < 3 && !automatic {
        return Ok(error("insufficient_messages"));
    }
    let mut common: Vec<_> = frequencies
        .into_iter()
        .filter(|(_, (n, u))| *n >= 2 && (u.len() >= 2 || *n >= 3))
        .collect();
    common.sort_by_key(|(_, (n, u))| std::cmp::Reverse((u.len(), *n)));
    let mut added = Vec::new();
    let capacity = cap(style).saturating_sub(count(db, scope, style)?);
    for (word, (n, _)) in common.into_iter().take(if style { 4 } else { 12 }) {
        if added.len() >= capacity {
            break;
        }
        let mut row = if style {
            json!({"situation":"日常群聊接话","expression":word,"status":"pending","source":"auto"})
        } else {
            json!({"content":word,"meaning":"","usage":"","example":"","risk":"","count":n,"status":"candidate","source":"auto"})
        };
        row["scope"] = scope.into();
        row["createdAt"] = now.into();
        row["updatedAt"] = now.into();
        if let Some(mut old) = existing(db, scope, style, &row)? {
            if !style && old["status"] != "rejected" {
                old["count"] = old["count"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(n as u64)
                    .into();
                old["updatedAt"] = now.into();
                save(db, style, &mut old)?
            }
            continue;
        }
        save(db, style, &mut row)?;
        added.push(row)
    }
    set(db, scope, style, "window", &json!({"id":newest,"at":now}))?;
    Ok(
        json!({"ok":true,"key":scope,"scope":scope,"added":added,"addedCount":added.len(),"analyzedCount":usable_count,"method":"local_frequency"}),
    )
}
