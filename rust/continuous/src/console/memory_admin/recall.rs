use super::*;
use crate::session_memory::clip;

pub(crate) fn record(
    db: &Connection,
    input: &Value,
    query: &str,
    owner: &str,
    prompt: &str,
    hits: usize,
) -> Result<()> {
    let key = facts::text(&input["key"]);
    let safe = |text: &str, max| {
        if crate::content_guard::sensitive(text) {
            "（敏感内容已隐藏）".to_owned()
        } else {
            clip(text, max)
        }
    };
    db.execute("INSERT INTO session_recall_v1(scope,speaker,query,hits,preview,created,profiles,recent,unread)
        VALUES(?,?,?,?,?,?,?,?,?)",params![key,clip(owner,48),safe(query,120),hits as i64,safe(prompt,240),
        input["now"].as_f64().unwrap_or_default() as i64,
        input["canRecallProfiles"]==true && input["contextRequest"]["recallProfiles"]==true,
        input["canReadRecent"]==true,input["canReadUnread"]==true])?;
    // One busy group must not evict another session's history.
    db.execute(
        "DELETE FROM session_recall_v1 WHERE scope=?1 AND id IN
        (SELECT id FROM session_recall_v1 WHERE scope=?1 ORDER BY id DESC LIMIT -1 OFFSET 300)",
        [key],
    )?;
    Ok(())
}

pub(crate) fn recall_scopes(db: &Connection) -> Result<Vec<String>> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='session_recall_v1')",[],|r|r.get(0))?;
    if !exists {
        return Ok(vec![]);
    }
    let mut stmt = db.prepare("SELECT DISTINCT scope FROM session_recall_v1")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.filter(|row| {
        row.as_ref()
            .map_or(true, |k| crate::sessions::canonical(k).as_ref() == Some(k))
    })
    .collect()
}

fn limit(v: &Value) -> usize {
    v.as_u64()
        .or_else(|| facts::text(v).parse::<u64>().ok())
        .filter(|n| *n != 0)
        .unwrap_or(40)
        .min(100) as usize
}

pub fn list(db: &Connection, input: &Value) -> Result<Value> {
    facts::init(db)?;
    let mut stmt = db.prepare(
        "SELECT id,scope,speaker,query,hits,preview,created FROM session_recall_v1
        WHERE scope=? AND profiles<=? AND recent<=? AND unread<=? ORDER BY id DESC LIMIT ?",
    )?;
    let rows=stmt.query_map(params![facts::text(&input["key"]),input["canRecallProfiles"]==true,
        input["canReadRecent"]==true,input["canReadUnread"]==true,limit(&input["limit"]) as i64],|r|Ok(json!({
            "id":r.get::<_,i64>(0)?,"scope":r.get::<_,String>(1)?,"speakerId":r.get::<_,String>(2)?,
            "query":r.get::<_,String>(3)?,"hitCount":r.get::<_,i64>(4)?,"preview":r.get::<_,String>(5)?,"createdAt":r.get::<_,i64>(6)?
        })))?.collect::<Result<Vec<_>>>()?;
    Ok(json!({"ok":true,"recalls":rows}))
}

pub(crate) fn aggregate_recalls(rows: Vec<Value>, req: &Value) -> Value {
    let mut all = vec![];
    for mut row in rows {
        if row["ok"] != true {
            return row;
        }
        if let Some(items) = row["recalls"].as_array_mut() {
            all.append(items);
        }
    }
    all.sort_by_key(|r| std::cmp::Reverse(r["id"].as_i64()));
    all.truncate(limit(&req["query"]["limit"]));
    json!({"ok":true,"recalls":all})
}

pub fn preview(db: &Connection, input: &Value) -> Result<Value> {
    // Existing renderers may initialize tables on an empty database. Keep
    // even those DDL side effects out of preview transactions.
    db.execute_batch("SAVEPOINT memory_preview")?;
    let result = render(db, input);
    db.execute_batch("ROLLBACK TO memory_preview; RELEASE memory_preview")?;
    result
}

fn render(db: &Connection, input: &Value) -> Result<Value> {
    let key = facts::text(&input["key"]);
    let private = key.strip_prefix("private:");
    let mode = facts::text(&input["mode"]);
    let speaker = facts::uid(&input["speakerId"]);
    if !matches!(mode, "" | "group" | "both" | "dm")
        || (speaker.is_empty() && input.get("speakerId").is_some() && input["speakerId"] != "")
        || private.is_some_and(|id| !speaker.is_empty() && id != speaker)
    {
        return Ok(fail("invalid_preview"));
    }
    let owner = private.unwrap_or(&speaker);
    let query = clip(facts::text(&input["query"]), 600);
    let want_group = matches!(mode, "both" | "group") || mode.is_empty() && private.is_none();
    let want_dm = matches!(mode, "both" | "dm") || mode.is_empty() && private.is_some();
    let mut out = json!({"ok":true});
    facts::init(db)?;
    if want_group && private.is_none() {
        out["groupPrompt"] = facts::prompt(db, input, &query, owner)?.0.into();
    }
    if want_dm
        && !owner.is_empty()
        && (private.is_some() || input["previewPrivateKey"] == format!("private:{owner}"))
    {
        let mut scoped = input.clone();
        scoped["key"] = format!("private:{owner}").into();
        out["dmPrompt"] = facts::prompt(db, &scoped, &query, owner)?.0.into();
    }
    if out["groupPrompt"].is_null() && out["dmPrompt"].is_null() {
        return Ok(fail("scope_mismatch"));
    }
    if mode == "both" && (out["dmPrompt"].is_null() || out["groupPrompt"].is_null()) {
        out["partial"] = true.into();
    }
    out["prompt"] = if out["groupPrompt"].is_string() {
        out["groupPrompt"].clone()
    } else {
        out["dmPrompt"].clone()
    };
    Ok(out)
}
