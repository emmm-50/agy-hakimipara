//! Scoped extensions to history_store's member_profiles. The session owner
//! validates the operation, key and grant, and owns the entire transaction.
mod active;
pub(crate) use active::active;
mod affection;
mod maintenance;
mod overview;

use crate::facts::{bounded, text, uid};
use crate::session_memory::clip;
use crate::speaker::sanitize_display_name;
use crate::view::sanitize_str;
use hakimi_bm25::affection::round_affection_score;
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};

pub(crate) use affection::{confirmed, tool_delta, tool_target};

pub(crate) fn affection_stages() -> &'static Value {
    &affection::STAGES
}

pub(crate) fn permission(op: &str) -> Option<&'static str> {
    Some(match op {
        "memoryOverview" | "affectionOverview" | "getMemberDetail" | "getProfile"
        | "listProfiles" | "listAffectionLogs" => "canReadProfiles",
        "upsertProfile" | "deleteProfile" | "setMemberAffection" => "canWriteProfiles",
        "applyAffectionDelta" => "canAdjustAffection",
        "updateFact" | "deleteFact" | "consolidateFacts" => "canMaintainFacts",
        _ => return None,
    })
}

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS profile_details_v1(
        scope TEXT NOT NULL,user_id TEXT NOT NULL,details TEXT NOT NULL,
        PRIMARY KEY(scope,user_id)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS affection_logs_v1(
        id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,user_id TEXT NOT NULL,
        day INTEGER NOT NULL,applied REAL NOT NULL,automatic INTEGER NOT NULL,entry TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS affection_member_v1 ON affection_logs_v1(scope,user_id,day,id);
        CREATE TABLE IF NOT EXISTS affection_eval_v1(scope TEXT PRIMARY KEY,ts INTEGER NOT NULL) WITHOUT ROWID;")
}

fn gid(key: &str) -> &str {
    key.strip_prefix("group:").unwrap_or("private")
}
fn now(input: &Value) -> i64 {
    input["now"].as_f64().unwrap_or_default() as i64
}
fn clean(v: &Value, n: usize) -> String {
    clip(&sanitize_str(text(v)), n)
}

fn load(db: &Connection, key: &str, user: &str) -> Result<Option<Value>> {
    db.query_row("SELECT p.nickname,p.summary,p.tags_json,p.msg_count,p.interaction_count,p.affinity,
        p.affinity_locked,p.last_seen_at,p.updated_at,d.details FROM member_profiles p
        LEFT JOIN profile_details_v1 d ON d.scope=?1 AND d.user_id=p.user_id
        WHERE p.group_id=?2 AND p.user_id=?3",params![key,gid(key),user],|r|{
        let score=round_affection_score(r.get(5)?);
        let mut p=json!({"groupId":gid(key),"userId":user,"nickname":r.get::<_,String>(0)?,
            "summary":r.get::<_,String>(1)?,"tags":serde_json::from_str::<Vec<String>>(&r.get::<_,String>(2)?).unwrap_or_default(),
            "msgCount":r.get::<_,i64>(3)?,"interactionCount":r.get::<_,i64>(4)?,
            "affinity":score,"affinityLocked":r.get::<_,bool>(6)?,"affinityStage":affection::stage(score),
            "lastSeenAt":r.get::<_,i64>(7)?,"updatedAt":r.get::<_,i64>(8)?,
            "aliases":[],"jokes":[],"relation":"","affinityNote":"","affinityUpdatedAt":0});
        let details=r.get::<_,Option<String>>(9)?.and_then(|s|serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
        for k in ["aliases","jokes","relation","affinityNote","affinityUpdatedAt","dmSummary","dmNickname","dmRelation"] {
            if let Some(v)=details.get(k){p[k]=v.clone();}
        }
        Ok(p)
    }).optional()
}

fn save(db: &Connection, key: &str, user: &str, p: &Value, ts: i64) -> Result<()> {
    let mut details = json!({});
    for k in [
        "aliases",
        "jokes",
        "relation",
        "affinityNote",
        "affinityUpdatedAt",
        "dmSummary",
        "dmNickname",
        "dmRelation",
    ] {
        if let Some(v) = p.get(k) {
            details[k] = v.clone();
        }
    }
    db.execute("INSERT INTO profile_details_v1 VALUES(?,?,?) ON CONFLICT(scope,user_id) DO UPDATE SET details=excluded.details",params![key,user,details.to_string()])?;
    db.execute("INSERT INTO member_profiles(group_id,user_id,nickname,summary,tags_json,affinity,affinity_locked,last_seen_at,updated_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8) ON CONFLICT(group_id,user_id) DO UPDATE SET
        nickname=excluded.nickname,summary=excluded.summary,tags_json=excluded.tags_json,
        affinity=excluded.affinity,affinity_locked=excluded.affinity_locked,updated_at=excluded.updated_at",
        params![gid(key),user,text(&p["nickname"]),text(&p["summary"]),p["tags"].to_string(),
        p["affinity"].as_f64().unwrap_or(0.),p["affinityLocked"]==true,ts])?;
    Ok(())
}

fn update(p: &mut Value, input: &Value) {
    for (field, max) in [
        ("summary", 240),
        ("relation", 60),
        ("dmNickname", 40),
        ("dmSummary", 240),
        ("dmRelation", 60),
    ] {
        if let Some(v) = input.get(field) {
            p[field] = clean(v, max).into();
        }
    }
    for (field, n, size) in [("tags", 8, 60), ("aliases", 8, 30), ("jokes", 12, 120)] {
        if let Some(items) = input[field].as_array() {
            p[field] = items
                .iter()
                .map(|v| clean(v, size))
                .filter(|s| !s.is_empty())
                .take(n)
                .collect::<Vec<_>>()
                .into();
        }
    }
}

fn list(db: &Connection, key: &str, user: &str, limit: i64) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT user_id FROM member_profiles WHERE group_id=?1 AND (?2='' OR user_id=?2)
        ORDER BY affinity DESC,msg_count DESC,last_seen_at DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![gid(key), user, limit], |r| r.get::<_, String>(0))?;
    let mut profiles = vec![];
    for row in rows {
        if let Some(p) = load(db, key, &row?)? {
            profiles.push(p);
        }
    }
    Ok(profiles)
}

pub(crate) fn run(db: &Connection, input: &Value) -> Result<Value> {
    let op = text(&input["op"]);
    let key = text(&input["key"]);
    let Some(flag) = permission(op) else {
        return Ok(json!({"ok":false,"error":"unknown_operation"}));
    };
    if input[flag] != true {
        return Ok(json!({"ok":false,"error":"tool_denied"}));
    }
    if flag == "canMaintainFacts" {
        return maintenance::run(db, input);
    }
    init(db)?;
    let private = key.strip_prefix("private:");
    let mut user = uid(&input["userId"]);
    if let Some(name) = text(&input["userId"])
        .strip_prefix("name:")
        .filter(|n| !n.is_empty() && n.encode_utf16().count() <= 40)
    {
        user = format!("name:{name}");
    }
    if (user.is_empty() && !input["userId"].is_null() && input["userId"] != "")
        || private.is_some_and(|id| !user.is_empty() && id != user)
        || private.is_none()
            && ["dmSummary", "dmRelation", "dmNickname"]
                .iter()
                .any(|k| input.get(k).is_some())
        || input
            .get("groupId")
            .is_some_and(|v| crate::js::js_to_string(v) != gid(key))
    {
        return Ok(json!({"ok":false,"error":"scope_mismatch"}));
    }
    if let Some(id) = private {
        user = id.to_owned();
    }
    if matches!(
        op,
        "memoryOverview" | "affectionOverview" | "getMemberDetail"
    ) {
        return overview::read(db, input, key, &user);
    }
    let limit = bounded(&input["limit"], 40, 1, 100);
    if op == "listProfiles" {
        let profiles = list(db, key, &user, limit)?;
        return Ok(json!({"ok":true,"profiles":profiles}));
    }
    if op == "listAffectionLogs" {
        return affection::logs(db, key, &user, limit);
    }
    if user.is_empty() {
        return Ok(json!({"ok":false,"error":"missing_target"}));
    }
    if op == "deleteProfile" {
        let n = db.execute(
            "DELETE FROM member_profiles WHERE group_id=? AND user_id=?",
            params![gid(key), user],
        )?;
        db.execute(
            "DELETE FROM profile_details_v1 WHERE scope=? AND user_id=?",
            params![key, user],
        )?;
        return Ok(json!({"ok":n>0}));
    }
    let current = load(db, key, &user)?;
    if op == "getProfile" {
        return Ok(json!({"ok":current.is_some(),"profile":current}));
    }
    let mut p=current.unwrap_or_else(||json!({"tags":[],"affinity":0,"affinityLocked":false,"nickname":"","summary":"","affinityNote":""}));
    let name = sanitize_display_name(input.get("nickname"));
    if !name.is_empty() {
        p["nickname"] = name.into();
    }
    if op == "upsertProfile" {
        update(&mut p, input);
        save(db, key, &user, &p, now(input))?;
        return Ok(json!({"ok":true,"profile":load(db,key,&user)?}));
    }
    affection::adjust(db, input, &user, p, "llm")
}

pub(crate) fn prompt(db: &Connection, input: &Value, owner: &str) -> Result<Option<String>> {
    if input["canRecallProfiles"] != true || input["contextRequest"]["recallProfiles"] != true {
        return Ok(None);
    }
    let key = text(&input["key"]);
    let private = key.strip_prefix("private:");
    let user = private.unwrap_or(owner);
    if user.is_empty() {
        return Ok(None);
    }
    init(db)?;
    let Some(p) = load(db, key, user)? else {
        return Ok(None);
    };
    let pick = |dm: &str, k: &str| {
        if private.is_some() && !text(&p[dm]).is_empty() {
            text(&p[dm])
        } else {
            text(&p[k])
        }
    };
    let name = pick("dmNickname", "nickname");
    let rel = pick("dmRelation", "relation");
    let summary = pick("dmSummary", "summary");
    let join = |k: &str, n| {
        p[k].as_array()
            .into_iter()
            .flatten()
            .take(n)
            .map(text)
            .collect::<Vec<_>>()
            .join("/")
    };
    let tags = join("tags", 3);
    let jokes = if private.is_none() {
        join("jokes", 2)
    } else {
        String::new()
    };
    let cfg = &input["affectionConfig"];
    let score = p["affinity"].as_f64().unwrap_or_default();
    let locked = p["affinityLocked"] == true;
    if rel.is_empty()
        && summary.is_empty()
        && tags.is_empty()
        && jokes.is_empty()
        && (cfg["enabled"] == false || (!locked && (0.0..10.0).contains(&score)))
    {
        return Ok(None);
    }
    let mut parts = vec![sanitize_str(if name.is_empty() { user } else { name })];
    if !rel.is_empty() {
        parts.push(format!("关系:{}", sanitize_str(rel)));
    }
    if cfg["enabled"] != false {
        let s = &p["affinityStage"];
        let mut line = format!(
            "好感:{score}【{}{}{}】",
            text(&s["icon"]),
            text(&s["label"]),
            if locked { "🔒" } else { "" }
        );
        if cfg["injectPromptStyle"] != false {
            line.push_str(&format!("（态度指引：{}）", text(&s["promptHint"])));
        }
        parts.push(line);
    }
    if !tags.is_empty() {
        parts.push(format!("兴趣:{}", sanitize_str(&tags)));
    }
    if !summary.is_empty() {
        parts.push(sanitize_str(summary));
    }
    if !jokes.is_empty() {
        parts.push(format!("梗:{}", sanitize_str(&jokes)));
    }
    Ok(Some(format!(
        "- [{}画像] {}",
        if private.is_some() { "私聊" } else { "" },
        parts.join(" · ")
    )))
}
