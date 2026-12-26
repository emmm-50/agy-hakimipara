use super::*;
use hakimi_bm25::fusion::jaccard_bigram;

pub(super) fn detect(db: &Connection, key: &str, only: Option<i64>, now: i64) -> Result<usize> {
    let mut stmt=db.prepare("SELECT f.id,f.owner_uid,f.content,COALESCE(m.fact_key,'') FROM session_facts_v1 f LEFT JOIN session_fact_meta_v1 m ON m.scope=f.scope AND m.id=f.id WHERE f.scope=?1 AND f.archived=0 ORDER BY (f.id=?2) DESC,f.updated_at DESC,f.id DESC LIMIT 120")?;
    let facts = stmt
        .query_map(params![key, only], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;
    let mut count = 0;
    let mut insert=db.prepare("INSERT INTO session_conflicts_v1(scope,owner_uid,fact_key,left_fact_id,right_fact_id,reason,status,resolution,created_at,resolved_at) VALUES(?,?,?,?,?,?,'pending','',?,0) ON CONFLICT(scope,left_fact_id,right_fact_id) DO NOTHING")?;
    for (i, (id, user, body, field)) in facts.iter().enumerate() {
        if only.is_some_and(|v| v != *id) {
            break;
        }
        for (other, uid, content, k) in &facts[i + 1..] {
            if user != uid || body == content {
                continue;
            }
            let reason = if !field.is_empty() && field == k {
                format!("同属性键「{field}」存在不同表述")
            } else if (0.38..0.78).contains(&jaccard_bigram(body, content)) {
                "同范围内表述部分重叠，疑似状态变更或冲突".to_owned()
            } else {
                continue;
            };
            count += insert.execute(params![
                key,
                user,
                if field.is_empty() { k } else { field },
                id.min(other),
                id.max(other),
                reason,
                now
            ])?;
        }
    }
    Ok(count)
}
fn fact(db: &Connection, key: &str, id: i64) -> Result<Value> {
    db.prepare("SELECT owner_uid,kind,category,content,importance,hits,archived,created_at,updated_at FROM session_facts_v1 WHERE scope=? AND id=?")?.query_row(params![key,id],|r|Ok(json!({
        "id":id,"scope":key,"owner_uid":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"category":r.get::<_,String>(2)?,
        "content":r.get::<_,String>(3)?,"importance":r.get::<_,i64>(4)?,"hits":r.get::<_,i64>(5)?,"archived":r.get::<_,i64>(6)?,
        "created_at":r.get::<_,i64>(7)?,"updated_at":r.get::<_,i64>(8)?,"visibility":if key.starts_with("private:"){"dm"}else{"public"}
    })))
}
pub(super) fn list(db: &Connection, key: &str, args: &Value) -> Result<Value> {
    let status = match text(&args["status"]) {
        "" => "pending",
        s => s,
    };
    let limit = crate::facts::bounded(&args["limit"], 40, 1, 100);
    let mut stmt=db.prepare("SELECT id,owner_uid,fact_key,reason,status,resolution,created_at,resolved_at,left_fact_id,right_fact_id FROM session_conflicts_v1 WHERE scope=?1 AND (?2='all' OR status=?2) ORDER BY created_at DESC,id DESC LIMIT ?3")?;
    let rows=stmt.query_map(params![key,status,limit],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"scope":key,"ownerUid":r.get::<_,String>(1)?,
        "factKey":r.get::<_,String>(2)?,"reason":r.get::<_,String>(3)?,"status":r.get::<_,String>(4)?,"resolution":r.get::<_,String>(5)?,
        "createdAt":r.get::<_,i64>(6)?,"resolvedAt":r.get::<_,i64>(7)?,"leftFact":fact(db,key,r.get(8)?)?,"rightFact":fact(db,key,r.get(9)?)?})))?.collect::<Result<Vec<_>>>()?;
    Ok(json!({"ok":true,"conflicts":rows}))
}
pub(super) fn resolve(db: &Connection, key: &str, id: i64, mode: &str, now: i64) -> Result<Value> {
    let mode = match mode {
        "" => "keep_left",
        "keep_left" | "keep_right" | "archive_both" | "keep_both" => mode,
        _ => return Ok(fail("invalid_resolution")),
    };
    let Some((left,right))=db.query_row("SELECT left_fact_id,right_fact_id FROM session_conflicts_v1 WHERE scope=? AND id=? AND status='pending'",params![key,id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?else{return Ok(fail("conflict_not_pending"))};
    for (target, keep) in [(left, "keep_left"), (right, "keep_right")] {
        if mode != "keep_both" && mode != keep {
            let n = db.execute(
                "UPDATE session_facts_v1 SET archived=1,updated_at=? WHERE scope=? AND id=?",
                params![now, key, target],
            )?;
            if n != 1 {
                return Ok(fail("missing_conflict_fact"));
            }
        }
    }
    db.execute("UPDATE session_conflicts_v1 SET status='resolved',resolution=?,resolved_at=? WHERE scope=? AND id=?",params![mode,now,key,id])?;
    Ok(json!({"ok":true,"id":id,"resolution":mode}))
}
