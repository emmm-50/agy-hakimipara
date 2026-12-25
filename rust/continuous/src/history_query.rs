//! L0 reads use the caller's connection and one validated conversation key.
use crate::history_store::valid_scope;
use crate::js::{js_to_string, js_trim, num, num_json};
use crate::speaker::sanitize_display_name;
use crate::PreviewCuts;
use chrono::{Local, TimeZone};
use hakimi_bm25::{
    hybrid::{select, Item},
    receipt::MAX_SAFE_INTEGER,
    tokenize_multilingual,
};
use rusqlite::{params_from_iter, types::Value as Bind, Connection, Result};
use serde_json::{json, Value};
use std::collections::HashSet;

struct Event {
    id: i64,
    user: String,
    nickname: String,
    text: String,
    is_self: bool,
    at: f64,
}

impl Event {
    fn render(&self, cuts: &mut PreviewCuts<'_>) -> Value {
        let time = if self.at > 0. {
            Local
                .timestamp_millis_opt(self.at as i64)
                .single()
                .map(|d| d.format("%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "NaN-NaN NaN:NaN".into())
        } else {
            String::new()
        };
        let name = sanitize_display_name(Some(&Value::String(self.nickname.clone())));
        let nickname = if name.is_empty() { &self.user } else { &name };
        json!({"id":self.id,"userId":self.user,"nickname":nickname,
               "text":cuts.slice(&self.text,280),"isSelf":self.is_self,
               "createdAt":num_json(self.at),"timeText":time})
    }
}

// SQL fragments are internal constants. All identifiers supplied by the
// request, including scope and every search fragment, are bound parameters.
fn rows(db: &Connection, tail: &str, args: &[Bind]) -> Result<Vec<Event>> {
    let sql = format!(
        "SELECT e.id,e.user_id,e.nickname,e.text,e.is_self,e.created_at FROM raw_events e {tail}"
    );
    let mut stmt = db.prepare(&sql)?;
    let found = stmt.query_map(params_from_iter(args), |r| {
        Ok(Event {
            id: r.get(0)?,
            user: r.get(1)?,
            nickname: r.get(2)?,
            text: r.get(3)?,
            is_self: r.get(4)?,
            at: r.get(5)?,
        })
    })?;
    found.collect()
}

// Reserve the entire result set before slicing any one row: a marker
// introduced by the first row may already be ordinary text in a later one.
fn reserve_text(cuts: &mut PreviewCuts<'_>, events: &[Event]) {
    for event in events {
        cuts.reserve(&event.text);
        cuts.reserve(&event.nickname);
        cuts.reserve(&event.user);
    }
}

fn error(code: &str) -> Value {
    json!({"ok":false,"error":code,"items":[]})
}

fn limit(input: &Value, fallback: f64) -> i64 {
    let n = num(input.get("limit"));
    let n = if n.is_nan() || n == 0. { fallback } else { n };
    n.round().clamp(1., 50.) as i64
}

fn context(
    db: &Connection,
    input: &Value,
    scope: &str,
    cuts: &mut PreviewCuts<'_>,
) -> Result<Value> {
    let id = num(input.get("eventId"));
    if id.fract() != 0. || id <= 0. || id > MAX_SAFE_INTEGER {
        return Ok(error("invalid_event_id"));
    }
    let id = id as i64;
    let mut args = vec![Bind::Text(scope.into()), id.into()];
    let Some(anchor) = rows(db, "WHERE e.scope=? AND e.id=?", &args)?.pop() else {
        return Ok(error("event_not_found_in_scope"));
    };
    let count = |key: &str| {
        let n = num(input.get(key));
        if input[key].is_null() || input[key] == "" || !n.is_finite() {
            6i64
        } else {
            n.round().clamp(0., 20.) as i64
        }
    };
    args.push(count("before").into());
    let mut events = rows(
        db,
        "WHERE e.scope=? AND e.id<? ORDER BY e.id DESC LIMIT ?",
        &args,
    )?;
    events.reverse();
    events.push(anchor);
    args[2] = count("after").into();
    events.extend(rows(
        db,
        "WHERE e.scope=? AND e.id>? ORDER BY e.id ASC LIMIT ?",
        &args,
    )?);
    reserve_text(cuts, &events);
    let items: Vec<_> = events.iter().map(|e| e.render(cuts)).collect();
    Ok(json!({"ok":true,"scope":scope,"anchorId":id,"items":items}))
}

fn page(db: &Connection, input: &Value, scope: &str, cuts: &mut PreviewCuts<'_>) -> Result<Value> {
    let lim = limit(input, 20.);
    let id = num(input.get("beforeId")).round();
    let ts = num(input.get("beforeTs"));
    let mut args = vec![Bind::Text(scope.into())];
    let cursor = if id > 0. {
        args.push(id.into());
        "AND e.id<?"
    } else if ts > 0. {
        args.push(ts.into());
        "AND e.created_at<?"
    } else {
        ""
    };
    args.push((lim + 1).into());
    let events = rows(
        db,
        &format!("WHERE e.scope=? {cursor} ORDER BY e.id DESC LIMIT ?"),
        &args,
    )?;
    reserve_text(cuts, &events);
    let items: Vec<_> = events
        .iter()
        .take(lim as usize)
        .rev()
        .map(|e| e.render(cuts))
        .collect();
    let oldest = items.first().and_then(|v| v["id"].as_i64()).unwrap_or(0);
    Ok(
        json!({"ok":true,"scope":scope,"hasMore":events.len()>lim as usize,"oldestId":oldest,"items":items}),
    )
}

const NEWEST: &str = "ORDER BY e.created_at DESC, e.id DESC";

fn candidates(db: &Connection, base: &str, args: &mut Vec<Bind>, q: &str) -> Vec<Event> {
    let tokens: Vec<_> = tokenize_multilingual(q)
        .into_iter()
        .filter(|t| t.encode_utf16().count() >= 2)
        .take(6)
        .collect();
    let mut pool = Vec::new();
    if !tokens.is_empty() {
        let expr = tokens
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");
        args.push(expr.into());
        let sql = format!("JOIN raw_events_fts fts ON e.id=fts.rowid WHERE {base} AND raw_events_fts MATCH ? {NEWEST} LIMIT 160");
        // Like the JS entry point, retain substring retrieval when FTS is unavailable.
        pool = rows(db, &sql, args).unwrap_or_default();
        args.pop();
    }
    let fragments = std::iter::once(q)
        .chain(tokens.iter().map(String::as_str).filter(|t| {
            t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                || t.encode_utf16().count() >= 3
        }))
        .take(4);
    let mut likes = Vec::new();
    for fragment in fragments {
        likes.push("e.text LIKE ?");
        args.push(format!("%{fragment}%").into());
    }
    let sql = format!(
        "WHERE {base} AND ({}) {NEWEST} LIMIT 160",
        likes.join(" OR ")
    );
    let mut seen: HashSet<_> = pool.iter().map(|e| e.id).collect();
    for event in rows(db, &sql, args).unwrap_or_default() {
        if seen.insert(event.id) {
            pool.push(event);
        }
    }
    pool
}

fn search(
    db: &Connection,
    input: &Value,
    scope: &str,
    cuts: &mut PreviewCuts<'_>,
) -> Result<Value> {
    let raw = js_to_string(&input["query"]);
    let q = js_trim(&raw);
    let uid: String = js_to_string(&input["userId"])
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    // Node's SQLite binding converts a split surrogate to U+FFFD on UTF-8 input.
    let sender = String::from_utf16_lossy(
        &js_trim(&js_to_string(&input["sender"]))
            .encode_utf16()
            .take(40)
            .collect::<Vec<_>>(),
    );
    let mut base = String::from("e.scope=?");
    let mut args = vec![Bind::Text(scope.into())];
    if !uid.is_empty() {
        base.push_str(" AND e.user_id=?");
        args.push(uid.into());
    }
    if !sender.is_empty() {
        base.push_str(" AND e.nickname LIKE ?");
        args.push(format!("%{sender}%").into());
    }
    for (field, predicate) in [
        ("afterTs", " AND e.created_at>=?"),
        ("beforeTs", " AND e.created_at<=?"),
    ] {
        let ts = num(input.get(field));
        if ts > 0. {
            base.push_str(predicate);
            args.push(ts.into());
        }
    }
    let lim = limit(input, 15.);
    let off = num(input.get("offset")).round().max(0.) as i64;
    let (total, items): (i64, Vec<Value>) = if q.is_empty() {
        let total = db.query_row(
            &format!("SELECT COUNT(*) FROM raw_events e WHERE {base}"),
            params_from_iter(&args),
            |r| r.get(0),
        )?;
        args.extend([Bind::Integer(lim), Bind::Integer(off)]);
        let events = rows(
            db,
            &format!("WHERE {base} {NEWEST} LIMIT ? OFFSET ?"),
            &args,
        )?;
        reserve_text(cuts, &events);
        (total, events.iter().map(|e| e.render(cuts)).collect())
    } else {
        let pool = candidates(db, &base, &mut args, q);
        let docs: Vec<_> = pool
            .iter()
            .enumerate()
            .map(|(i, e)| Item {
                key: i as u32 + 1,
                pinned: false,
                time: e.at,
                text: if e.nickname.is_empty() {
                    e.text.clone()
                } else {
                    format!("{} {}", e.nickname, e.text)
                },
            })
            .collect();
        let ranked = select(&docs, q, docs.len() as f64);
        reserve_text(cuts, &pool);
        let items = ranked
            .iter()
            .skip(off as usize)
            .take(lim as usize)
            .map(|&i| pool[i].render(cuts))
            .collect();
        (ranked.len() as i64, items)
    };
    let next = off + items.len() as i64;
    Ok(
        json!({"ok":true,"scope":scope,"query":q,"total":total,"hasMore":next<total,"nextOffset":next,"items":items}),
    )
}

pub(crate) fn query(db: &Connection, input: &Value, cuts: &mut PreviewCuts<'_>) -> Result<Value> {
    let scope = js_trim(input["key"].as_str().unwrap_or_default());
    if !valid_scope(scope)
        || input
            .get("scope")
            .is_some_and(|v| v.as_str().map(js_trim) != Some(scope))
    {
        return Ok(error("invalid_scope"));
    }
    match input["op"].as_str() {
        Some("searchHistory") => search(db, input, scope, cuts),
        Some("getHistoryContext") => context(db, input, scope, cuts),
        Some("listHistoryPage") => page(db, input, scope, cuts),
        _ => Ok(error("invalid_operation")),
    }
}
