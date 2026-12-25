//! Explicit, scope-local maintenance. Never change ownership, visibility or L0.
use super::*;
use crate::facts;
use hakimi_bm25::fusion::jaccard_bigram;

pub(super) fn run(db: &Connection, input: &Value) -> Result<Value> {
    facts::init(db)?;
    let key = text(&input["key"]);
    let ts = now(input);
    if input["op"] == "consolidateFacts" {
        return consolidate(db, key, ts);
    }
    let Some(id) = input["id"]
        .as_i64()
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
    else {
        return Ok(json!({"ok":false,"reason":"invalid_id"}));
    };
    if input["op"] == "deleteFact" {
        let n = db.execute(
            "DELETE FROM session_facts_v1 WHERE scope=? AND id=?",
            params![key, id],
        )?;
        return Ok(json!({"ok":n==1,"id":id}));
    }
    let vis = if key.starts_with("private:") {
        "dm"
    } else {
        "public"
    };
    if input.get("visibility").is_some_and(|v| v != vis) || input.get("ownerUid").is_some() {
        return Ok(json!({"ok":false,"reason":"scope_mismatch"}));
    }
    let content = input.get("content").map(text);
    if content.is_some_and(|v| !facts::acceptable(v)) {
        return Ok(json!({"ok":false,"reason":"rejected_by_quality_gate"}));
    }
    let label = |field: &str, n, default: &str| {
        input.get(field).map(|v| {
            let s = clean(v, n);
            if s.is_empty() {
                default.to_owned()
            } else {
                s
            }
        })
    };
    let n=db.execute("UPDATE session_facts_v1 SET content=COALESCE(?,content),category=COALESCE(?,category),
        kind=COALESCE(?,kind),importance=COALESCE(?,importance),updated_at=? WHERE scope=? AND id=?",
        params![content,label("category",16,"其他"),label("kind",24,"fact"),input.get("importance").map(|v|bounded(v,3,1,5)),ts,key,id])?;
    Ok(if n == 1 {
        json!({"ok":true,"id":id})
    } else {
        json!({"ok":false,"reason":"not_found"})
    })
}

fn consolidate(db: &Connection, key: &str, ts: i64) -> Result<Value> {
    let pruned=db.execute("DELETE FROM session_facts_v1 WHERE scope=? AND archived=0 AND importance<=2 AND hits<=1 AND updated_at<?",
        params![key,ts.saturating_sub(30*86_400_000)])?;
    let mut stmt=db.prepare("SELECT id,owner_uid,content,hits,updated_at FROM session_facts_v1 WHERE scope=? AND archived=0
        ORDER BY owner_uid,importance DESC,hits DESC,updated_at DESC,id")?;
    let rows = stmt
        .query_map([key], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;
    let mut kept: Vec<(i64, String)> = Vec::new();
    let mut current = String::new();
    let mut merged = 0;
    for (id, owner, content, hits, updated) in rows {
        if owner != current {
            kept.clear();
            current = owner;
        }
        if let Some((target, _)) = kept
            .iter()
            .find(|(_, s)| s == &content || jaccard_bigram(s, &content) >= 0.78)
        {
            db.execute("UPDATE session_facts_v1 SET hits=hits+?,updated_at=MAX(updated_at,?) WHERE scope=? AND id=?",params![hits,updated,key,target])?;
            db.execute(
                "DELETE FROM session_facts_v1 WHERE scope=? AND id=?",
                params![key, id],
            )?;
            merged += 1;
        } else {
            kept.push((id, content));
        }
    }
    Ok(json!({"ok":true,"ranAt":ts,"mergedFacts":merged,"prunedFacts":pruned}))
}
