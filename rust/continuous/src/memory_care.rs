//! Console-only memory maintenance. No background job, global search,
//! credential access or remote model. Each operation is bound to one scope.
mod conflicts;
mod embedding;
mod member;
pub(crate) use embedding::put as set_vector;
pub(crate) use embedding::{cached_vector, vector};

use crate::facts::text;
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("
    CREATE TABLE IF NOT EXISTS session_relations_v1(
        id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,owner_uid TEXT NOT NULL,target_uid TEXT NOT NULL,
        target_name TEXT NOT NULL,relation TEXT NOT NULL,note TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS relations_owner_v1 ON session_relations_v1(scope,owner_uid,updated_at DESC);
    CREATE TABLE IF NOT EXISTS session_conflicts_v1(
        id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,owner_uid TEXT NOT NULL,fact_key TEXT NOT NULL,
        left_fact_id INTEGER NOT NULL,right_fact_id INTEGER NOT NULL,reason TEXT NOT NULL,status TEXT NOT NULL,
        resolution TEXT NOT NULL,created_at INTEGER NOT NULL,resolved_at INTEGER NOT NULL,UNIQUE(scope,left_fact_id,right_fact_id));
    CREATE INDEX IF NOT EXISTS conflicts_status_v1 ON session_conflicts_v1(scope,status,created_at DESC);
    CREATE TABLE IF NOT EXISTS session_fact_meta_v1(
        id INTEGER PRIMARY KEY,scope TEXT NOT NULL,fact_key TEXT NOT NULL,event_date TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS session_vectors_v1(
        id INTEGER PRIMARY KEY,scope TEXT NOT NULL,payload BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS session_care_log_v1(
        id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,action TEXT NOT NULL,at_ms INTEGER NOT NULL,detail TEXT NOT NULL);
    CREATE TRIGGER IF NOT EXISTS care_fact_delete_v1 AFTER DELETE ON session_facts_v1 BEGIN
        DELETE FROM session_vectors_v1 WHERE id=old.id;
        DELETE FROM session_fact_meta_v1 WHERE id=old.id;
        DELETE FROM session_conflicts_v1 WHERE scope=old.scope AND (left_fact_id=old.id OR right_fact_id=old.id);
    END;
    CREATE TRIGGER IF NOT EXISTS care_fact_edit_v1 AFTER UPDATE OF content ON session_facts_v1 WHEN old.content<>new.content BEGIN
        DELETE FROM session_vectors_v1 WHERE id=old.id;
        DELETE FROM session_conflicts_v1 WHERE scope=old.scope AND (left_fact_id=old.id OR right_fact_id=old.id);
    END;")
}

fn fail(reason: &str) -> Value {
    json!({"ok":false,"error":reason})
}
fn valid_user(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 48 && raw.bytes().all(|x| x.is_ascii_digit())
}
fn owner_allowed(key: &str, user: &str) -> bool {
    valid_user(user) && key.strip_prefix("private:").is_none_or(|id| id == user)
}
fn log(db: &Connection, key: &str, action: &str, now: i64, detail: Value) -> Result<()> {
    db.execute(
        "INSERT INTO session_care_log_v1(scope,action,at_ms,detail) VALUES(?,?,?,?)",
        params![key, action, now, detail.to_string()],
    )?;
    Ok(())
}

pub(crate) fn relations(db: &Connection, key: &str, user: &str) -> Result<Value> {
    if !owner_allowed(key, user) || !db.table_exists(None, "session_relations_v1")? {
        return Ok(json!([]));
    }
    let mut stmt=db.prepare("SELECT id,target_uid,target_name,relation,note,created_at,updated_at FROM session_relations_v1 WHERE scope=? AND owner_uid=? ORDER BY updated_at DESC,id DESC LIMIT 40")?;
    let rows=stmt.query_map(params![key,user],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"scope":key,"owner_uid":user,
        "target_uid":r.get::<_,String>(1)?,"target_name":r.get::<_,String>(2)?,"relation":r.get::<_,String>(3)?,
        "note":r.get::<_,String>(4)?,"created_at":r.get::<_,i64>(5)?,"updated_at":r.get::<_,i64>(6)?})))?.collect::<Result<Vec<_>>>()?;
    Ok(rows.into())
}
fn relation(db: &Connection, key: &str, args: &Value, now: i64) -> Result<Value> {
    let owner = crate::facts::uid(&args["ownerUid"]);
    let target = crate::facts::uid(&args["targetUid"]);
    let clean =
        |field: &str, n| crate::session_memory::clip(&crate::sanitize_str(text(&args[field])), n);
    let label = clean("relation", 40);
    let name = clean("targetName", 40);
    let note = clean("note", 160);
    if !owner_allowed(key, &owner)
        || label.is_empty()
        || target.is_empty() && name.is_empty()
        || [&label, &name, &note]
            .iter()
            .any(|s| crate::sensitive_text(s))
    {
        return Ok(fail("invalid_relation"));
    }
    let existing=db.query_row("SELECT id FROM session_relations_v1 WHERE scope=? AND owner_uid=? AND target_uid=? AND (target_uid<>'' OR target_name=?) LIMIT 1",
        params![key,owner,target,name],|r|r.get::<_,i64>(0)).optional()?;
    let id = if let Some(id) = existing {
        db.execute("UPDATE session_relations_v1 SET target_name=COALESCE(NULLIF(?,''),target_name),relation=?,note=COALESCE(NULLIF(?,''),note),updated_at=? WHERE scope=? AND id=?",params![name,label,note,now,key,id])?;
        id
    } else {
        db.execute("INSERT INTO session_relations_v1(scope,owner_uid,target_uid,target_name,relation,note,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?)",params![key,owner,target,name,label,note,now,now])?;
        db.last_insert_rowid()
    };
    Ok(json!({"ok":true,"id":id,"updated":existing.is_some()}))
}
pub(crate) fn fact_changed(db: &Connection, scope: &str, id: i64, now: i64) -> Result<()> {
    init(db)?;
    conflicts::detect(db, scope, Some(id), now)?;
    Ok(())
}
fn authorize(input: &Value, path: &str, method: &str) -> bool {
    if input["canUseConsole"] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || input["paused"] == true
    {
        return false;
    }
    let fields: &[&str] = match (method, path) {
        ("GET", "/api/memory-v2/conflicts" | "/api/semantic-aux") => &["canRecallFacts"],
        ("POST", "/api/memory-v2/conflict-resolve" | "/api/semantic-aux/sync-embeddings") => {
            &["canRecallFacts", "canMaintainFacts"]
        }
        ("POST", "/api/memory-v2/relation" | "/api/memory-v2/relation-delete") => {
            &["canReadProfiles", "canWriteProfiles"]
        }
        (
            "POST",
            "/api/memory-v2/flush" | "/api/memory-v2/sleep" | "/api/memory-v2/member-consolidate",
        ) => &[
            "canReadHistory",
            "canReadRecent",
            "canReadUnread",
            "canReadProfiles",
            "canWriteProfiles",
            "canMaintainFacts",
            "canRecallFacts",
        ],
        _ => return false,
    };
    fields.iter().all(|&key| input[key] == true)
}
fn action(db: &Connection, input: &Value, path: &str, args: &Value) -> Result<Value> {
    crate::facts::init(db)?;
    crate::profiles::init(db)?;
    init(db)?;
    let key = text(&input["key"]);
    let now = input["now"].as_i64().unwrap_or_default();
    let id = args["id"]
        .as_i64()
        .or_else(|| text(&args["id"]).parse().ok())
        .unwrap_or_default();
    let result = match path {
        "/api/memory-v2/relation" => relation(db, key, args, now)?,
        "/api/memory-v2/relation-delete" => {
            json!({"ok":db.execute("DELETE FROM session_relations_v1 WHERE scope=? AND id=?",params![key,id])?==1,"id":id})
        }
        "/api/memory-v2/conflicts" => return conflicts::list(db, key, args),
        "/api/memory-v2/conflict-resolve" => {
            conflicts::resolve(db, key, id, text(&args["resolution"]), now)?
        }
        "/api/memory-v2/member-consolidate" => member::single(db, key, args, now)?,
        "/api/memory-v2/flush" | "/api/memory-v2/sleep" => {
            let sleep = member::sleep(db, key, input, now)?;
            if path.ends_with("/flush") {
                let new = conflicts::detect(db, key, None, now)?;
                json!({"ok":true,"sleep":sleep,"newConflicts":new,"deepConsolidated":0})
            } else {
                json!({"ok":true,"result":sleep})
            }
        }
        "/api/semantic-aux" => return embedding::status(db, key),
        "/api/semantic-aux/sync-embeddings" => embedding::sync(db, key, args)?,
        _ => return Ok(fail("unknown_memory_operation")),
    };
    if result["ok"] == true {
        log(db, key, path, now, result.clone())?
    }
    Ok(result)
}

pub fn handle(
    db: &Connection,
    input: &Value,
    path: &str,
    method: &str,
    args: &Value,
) -> Result<Value> {
    if !authorize(input, path, method) {
        return Ok(fail("console_denied"));
    }
    let key = text(&input["key"]);
    if crate::sessions::canonical(key).as_deref() != Some(key)
        || ["key", "scope", "sessionKey"]
            .iter()
            .any(|&field| args.get(field).is_some_and(|v| v != key))
        || args.get("groupId").is_some_and(|g| {
            crate::js::js_to_string(g) != key.strip_prefix("group:").unwrap_or("private")
        })
    {
        return Ok(fail("scope_mismatch"));
    }
    db.execute_batch("SAVEPOINT scope_memory_care")?;
    let outcome = action(db, input, path, args);
    if outcome.as_ref().is_ok_and(|v| v["ok"] == true) {
        db.execute_batch("RELEASE scope_memory_care")?;
    } else {
        db.execute_batch("ROLLBACK TO scope_memory_care; RELEASE scope_memory_care")?;
    }
    outcome
}
