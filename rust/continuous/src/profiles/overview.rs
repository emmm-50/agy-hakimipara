//! Read one canonical scope only. Missing grants omit sections rather than
//! describing inaccessible data as an empty database.
use super::*;

fn facts(
    db: &Connection,
    key: &str,
    user: &str,
    archived: bool,
    query: &str,
) -> Result<Vec<Value>> {
    let limit = if archived {
        60
    } else if !user.is_empty() {
        80
    } else if query.is_empty() {
        50
    } else {
        35
    };
    let mut stmt=db.prepare("SELECT id,owner_uid,kind,category,content,importance,hits,created_at,updated_at
        FROM session_facts_v1 WHERE scope=?1 AND archived=?2 AND (?3='' OR owner_uid=?3)
        AND (?4='' OR instr(lower(content),lower(?4))>0)
        ORDER BY CASE WHEN ?3<>'' AND NOT ?2 THEN importance END DESC, updated_at DESC,id DESC LIMIT ?5")?;
    let rows=stmt.query_map(params![key,archived,user,query,limit],|r|Ok(json!({
        "scope":key,"visibility":if key.starts_with("private:"){"dm"}else{"public"},
        "archived":i64::from(archived),"id":r.get::<_,i64>(0)?,"owner_uid":r.get::<_,String>(1)?,
        "kind":r.get::<_,String>(2)?,"category":r.get::<_,String>(3)?,"content":r.get::<_,String>(4)?,
        "importance":r.get::<_,i64>(5)?,"hits":r.get::<_,i64>(6)?,"created_at":r.get::<_,i64>(7)?,"updated_at":r.get::<_,i64>(8)?
    })))?;
    rows.collect()
}

fn detail(db: &Connection, input: &Value, key: &str, user: &str) -> Result<Value> {
    if user.is_empty() {
        return Ok(json!({"ok":false,"error":"missing_target"}));
    }
    let mut out = json!({"ok":true,"profile":load(db,key,user)?,"affectionLogs":affection::logs(db,key,user,30)?["logs"]});
    out["relations"] = crate::memory_care::relations(db, key, user)?;
    if input["canRecallFacts"] == true {
        crate::facts::init(db)?;
        let name = if key.starts_with("private:") {
            "dmFacts"
        } else {
            "publicFacts"
        };
        out[name] = facts(db, key, user, false, "")?.into();
        out["archivedFacts"] = facts(db, key, user, true, "")?.into();
    }
    if ["canReadHistory", "canReadRecent", "canReadUnread"]
        .iter()
        .all(|k| input[k] == true)
    {
        let mut stmt = db.prepare(
            "SELECT id,nickname,text,is_self,created_at FROM raw_events
            WHERE scope=? AND user_id=? ORDER BY created_at DESC,id DESC LIMIT 30",
        )?;
        let events = stmt
            .query_map(params![key, user], |r| {
                Ok(json!({
                    "id":r.get::<_,i64>(0)?,"scope":key,"groupId":gid(key),"userId":user,
                    "nickname":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?,
                    "isSelf":r.get::<_,bool>(3)?,"createdAt":r.get::<_,i64>(4)?
                }))
            })?
            .collect::<Result<Vec<_>>>()?;
        out["events"] = events.into();
    }
    Ok(out)
}

pub(super) fn read(db: &Connection, input: &Value, key: &str, user: &str) -> Result<Value> {
    if input["op"] == "getMemberDetail" {
        return detail(db, input, key, user);
    }
    let q = ["q", "query", "factQuery"]
        .into_iter()
        .map(|k| text(&input[k]))
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let affection_only = input["op"] == "affectionOverview";
    let limit = if affection_only {
        bounded(&input["limit"], 100, 20, 100)
    } else {
        60
    };
    let scope_user = key.strip_prefix("private:").unwrap_or("");
    let mut profiles = list(db, key, scope_user, limit)?;
    if affection_only {
        let mut counts = json!({"total":profiles.len(),"locked":0});
        for s in affection::STAGES.as_array().unwrap() {
            counts[text(&s["key"])] = 0.into();
        }
        let stage = text(&input["stage"]);
        let locked =
            input["lockedOnly"] == true || input["locked"] == "1" || input["locked"] == true;
        let needle = q.to_lowercase();
        profiles.retain(|p| {
            let k = text(&p["affinityStage"]["key"]);
            counts[k] = (counts[k].as_u64().unwrap_or(0) + 1).into();
            if p["affinityLocked"] == true {
                counts["locked"] = (counts["locked"].as_u64().unwrap_or(0) + 1).into();
            }
            (!locked || p["affinityLocked"] == true)
                && (stage.is_empty() || stage == k)
                && (needle.is_empty()
                    || [
                        "nickname",
                        "dmNickname",
                        "userId",
                        "groupId",
                        "relation",
                        "affinityNote",
                    ]
                    .iter()
                    .map(|field| text(&p[field]))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
                    .contains(&needle))
        });
        let logs = affection::logs(db, key, scope_user, 40)?;
        return Ok(
            json!({"ok":true,"config":input["affectionConfig"],"stages":affection_stages(),"stageCounts":counts,"profiles":profiles,"recentLogs":logs["logs"]}),
        );
    }
    let total: i64 = db.query_row(
        "SELECT COUNT(*) FROM member_profiles WHERE group_id=?1 AND (?2='' OR user_id=?2)",
        params![gid(key), scope_user],
        |r| r.get(0),
    )?;
    let mut out = json!({"ok":true,"profiles":profiles,"counts":{"l2":total}});
    if input["canReadHistory"] == true {
        let count: i64 = db.query_row(
            "SELECT COUNT(*) FROM raw_events WHERE scope=?",
            [key],
            |r| r.get(0),
        )?;
        out["counts"]["l0"] = count.into();
    }
    if input["canRecallFacts"] == true {
        crate::facts::init(db)?;
        for (field, archived) in [("l1", false), ("archived", true)] {
            let count: i64 = db.query_row(
                "SELECT COUNT(*) FROM session_facts_v1 WHERE scope=? AND archived=?",
                params![key, archived],
                |r| r.get(0),
            )?;
            out["counts"][field] = count.into();
        }
        if scope_user.is_empty() {
            out["facts"] = facts(db, key, "", false, q)?.into();
        }
    }
    Ok(out)
}
