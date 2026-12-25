//! Shared ledger in the session owner's transaction. Only the trusted caller
//! supplies policy and per-operation public content approval (after JS audit).
mod text;
pub(crate) use text::clean;

use crate::js::{js_to_string, js_trim, js_truthy, num};
use hakimi_bm25::{rank_by_bm25, Options};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS shared_entry_v1 (
            id TEXT NOT NULL UNIQUE, visibility TEXT NOT NULL CHECK(visibility IN ('owner','public')),
            category TEXT NOT NULL, content TEXT NOT NULL, folded TEXT NOT NULL,
            source TEXT NOT NULL, pinned INTEGER NOT NULL, created INTEGER NOT NULL,
            updated INTEGER NOT NULL, UNIQUE(visibility, folded)
        );
        CREATE TABLE IF NOT EXISTS shared_config_v1 (id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS shared_rate_v1 (source TEXT NOT NULL, at_ms INTEGER NOT NULL);"
    )
}

pub(crate) fn handles(op: &str) -> bool {
    matches!(
        op,
        "querySharedMemory" | "upsertSharedMemory" | "pinSharedMemory" | "removeSharedMemory"
    )
}

pub(crate) fn owner(input: &Value) -> bool {
    let id = &input["policy"]["ownerQQ"];
    if !(id.is_number() || id.is_string()) {
        return false;
    }
    let raw = js_to_string(id);
    let digits = js_trim(&raw);
    digits.bytes().all(|c| c.is_ascii_digit())
        && input["key"]
            .as_str()
            .and_then(|s| s.strip_prefix("private:"))
            .is_some_and(|key| key == digits.trim_start_matches('0') && !key.is_empty())
}

fn enabled(config: &Value, key: &str) -> bool {
    config.get(key).is_none_or(js_truthy)
}

pub(crate) fn visible(db: &Connection, private: bool) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT id,visibility,category,content,source,pinned,created,updated
         FROM shared_entry_v1 WHERE ?1 OR visibility='public'
         ORDER BY pinned DESC, updated DESC, rowid DESC",
    )?;
    let rows = stmt.query_map([private], |row| {
        Ok(json!({
            "id":row.get::<_,String>(0)?, "visibility":row.get::<_,String>(1)?,
            "category":row.get::<_,String>(2)?, "content":row.get::<_,String>(3)?,
            "source":row.get::<_,String>(4)?, "pinned":row.get::<_,bool>(5)?,
            "createdAt":row.get::<_,i64>(6)?, "updatedAt":row.get::<_,i64>(7)?
        }))
    })?;
    rows.collect()
}

pub(crate) fn config(db: &Connection, policy: &Value) -> Result<Value> {
    let stored: Option<String> = db
        .query_row(
            "SELECT settings FROM shared_config_v1 WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let saved = stored
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_default();
    let mut cfg = json!({});
    for key in [
        "enabled",
        "injectOwnerPrivate",
        "injectGroupPublic",
        "allowCatWritePublic",
    ] {
        // A persisted console preference cannot override a trusted revocation.
        cfg[key] = (enabled(policy, key) && enabled(&saved, key)).into();
    }
    for (key, default, min, max) in [("maxEntries", 120, 20, 500), ("promptInjectMax", 12, 0, 40)] {
        let n = num(saved.get(key).or_else(|| policy.get(key)));
        cfg[key] = if n.is_finite() {
            (n.round() as i64).clamp(min, max)
        } else {
            default
        }
        .into();
    }
    Ok(cfg)
}

pub(crate) fn inject(input: &mut Value, db: &Connection) -> Result<()> {
    let cfg = &config(db, &input["policy"]["sharedMemory"])?;
    if !input["contextRequest"].is_object()
        || input["canReadSharedMemory"] != true
        || !enabled(cfg, "enabled")
    {
        return Ok(());
    }
    let private = owner(input);
    if !private
        && !input["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("group:"))
    {
        return Ok(());
    }
    input["contextRequest"]["sharedConfig"] = cfg.clone();
    input["contextRequest"]["sharedEntries"] = Value::Array(visible(db, private)?);
    Ok(())
}

pub(crate) fn query(input: &Value, db: &Connection, private: bool) -> Result<Value> {
    let keyword = js_trim(input["keyword"].as_str().unwrap_or(""));
    let kw = keyword.to_lowercase();
    let mut hits = Vec::new();
    let mut rest = Vec::new();
    let mut texts = Vec::new();
    for row in visible(db, private)? {
        if matches!(input["visibility"].as_str(), Some("public" | "owner"))
            && row["visibility"] != input["visibility"]
            || js_truthy(&input["category"])
                && input["category"] != "all"
                && row["category"] != input["category"]
        {
            continue;
        }
        let content = js_to_string(&row["content"]);
        let source = js_to_string(&row["source"]);
        let category = js_to_string(&row["category"]);
        if kw.is_empty()
            || format!("{content} {source} {category}")
                .to_lowercase()
                .contains(&kw)
        {
            hits.push(row);
        } else {
            texts.push(format!("{content} {category} {source}"));
            rest.push(row);
        }
    }
    let docs: Vec<_> = texts.iter().map(String::as_str).collect();
    for hit in rank_by_bm25(
        &docs,
        keyword,
        Options {
            min_score: 0.12,
            ..Options::default()
        },
    ) {
        hits.push(rest[hit.index].take());
    }
    let total = hits.len();
    let limit = num(input.get("limit"));
    hits.truncate(if limit.is_nan() || limit == 0. {
        30
    } else {
        limit.clamp(1., 200.) as usize
    });
    Ok(json!({"ok":true,"isOwnerSession":private,"totalVisible":total,"items":hits}))
}

fn fail(error: &str) -> Value {
    json!({"ok":false,"error":error})
}

pub(crate) fn run(input: &Value, db: &Connection) -> Result<Value> {
    apply(input, db, false)
}

pub(crate) fn admin_upsert(input: &Value, db: &Connection) -> Result<Value> {
    let mut request = input.clone();
    request["op"] = "upsertSharedMemory".into();
    apply(&request, db, true)
}

fn apply(input: &Value, db: &Connection, admin: bool) -> Result<Value> {
    let cfg = &config(db, &input["policy"]["sharedMemory"])?;
    if !admin && !enabled(cfg, "enabled") {
        return Ok(fail("shared_memory_disabled"));
    }
    let private = owner(input);
    let read = input["canReadSharedMemory"] == true;
    if input["op"] == "querySharedMemory" {
        return if read {
            query(input, db, private)
        } else {
            Ok(fail("permission_denied"))
        };
    }
    if input["canWriteSharedMemory"] != true {
        return Ok(fail("permission_denied"));
    }
    let Some(now) = input["now"].as_i64().filter(|n| *n >= 0) else {
        return Ok(fail("invalid_request"));
    };
    let approved = input["sharedPublicApproved"] == true;
    if input["op"] == "upsertSharedMemory" {
        let public = !private || input["visibility"] == "public";
        if !private && !enabled(cfg, "allowCatWritePublic") {
            return Ok(fail("permission_denied"));
        }
        if public && !approved {
            return Ok(fail("public_review_required"));
        }
        let content = text::clean(input["content"].as_str().unwrap_or(""), !private);
        if public
            && (input["content"]
                .as_str()
                .is_some_and(crate::content_guard::sensitive)
                || crate::content_guard::sensitive(&content))
        {
            return Ok(fail("content_blocked"));
        }
        if content.is_empty() {
            return Ok(fail("empty_content"));
        }
        let visibility = if public { "public" } else { "owner" };
        let source = if admin {
            "console"
        } else if private {
            "qq-owner"
        } else {
            input["key"].as_str().unwrap_or_default()
        };
        let category = match input["category"].as_str() {
            Some(cat @ ("event" | "note" | "group_fun" | "preference")) => cat,
            _ if private => "note",
            _ => "group_fun",
        };
        let pinned = private && js_truthy(&input["pinned"]);
        let folded = content.to_lowercase();
        let existing: Option<String> = db
            .query_row(
                "SELECT id FROM shared_entry_v1 WHERE visibility=? AND folded=?",
                params![visibility, folded],
                |r| r.get(0),
            )
            .optional()?;
        let updated = existing.is_some();
        let id = if let Some(id) = existing {
            db.execute("UPDATE shared_entry_v1 SET category=?,source=?,pinned=max(pinned,?),updated=? WHERE id=?",
                params![category,source,pinned,now,id])?;
            id
        } else {
            if !private {
                db.execute("DELETE FROM shared_rate_v1 WHERE at_ms<=?", [now - 180_000])?;
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM shared_rate_v1 WHERE source=?",
                    [source],
                    |r| r.get(0),
                )?;
                if count >= 2 {
                    return Ok(fail("shared_rate_limited"));
                }
                db.execute(
                    "INSERT INTO shared_rate_v1 VALUES(?,?)",
                    params![source, now],
                )?;
            }
            db.query_row(
                "INSERT INTO shared_entry_v1 VALUES('sm_'||lower(hex(randomblob(6))),?1,?2,?3,?4,?5,?6,?7,?7) RETURNING id",
                params![visibility,category,content,folded,source,pinned,now],|r|r.get::<_,String>(0))?
        };
        let limit = num(cfg.get("maxEntries"));
        let cap = if limit.is_finite() {
            limit.round().clamp(20., 500.) as i64
        } else {
            120
        };
        db.execute(
            "DELETE FROM shared_entry_v1 WHERE rowid IN (
            SELECT rowid FROM shared_entry_v1 WHERE NOT pinned AND source GLOB 'group:*'
            ORDER BY updated DESC,rowid DESC LIMIT -1 OFFSET ?)",
            [cap * 2 / 5],
        )?;
        // Public writes must never evict owner rows, even after a policy change.
        db.execute(
            "DELETE FROM shared_entry_v1 WHERE (?1 OR visibility='public') AND rowid IN (
            SELECT rowid FROM shared_entry_v1 ORDER BY pinned DESC,
            (NOT pinned AND visibility='owner') DESC,updated DESC,rowid DESC LIMIT -1 OFFSET ?2)",
            params![private, cap],
        )?;
        let mut out = json!({"ok":true});
        if read {
            out["updatedExisting"] = updated.into();
            out["downgradedToOwner"] = false.into();
            out["entry"] = visible(db, private)?
                .into_iter()
                .find(|e| e["id"] == id)
                .unwrap_or(Value::Null);
        }
        return Ok(out);
    }

    // The QQ model route only grants non-owner sessions query and add.
    if !private {
        return Ok(fail("permission_denied"));
    }
    let id = js_trim(input["id"].as_str().unwrap_or(""));
    let Some(mut row) = visible(db, true)?.into_iter().find(|e| e["id"] == id) else {
        return Ok(fail("not_found"));
    };
    if row["visibility"] == "public" && !approved {
        return Ok(fail("public_review_required"));
    }
    let mut out = json!({"ok":true});
    match input["op"].as_str() {
        Some("pinSharedMemory") => {
            let pinned = input["pinned"].as_bool().unwrap_or(true);
            db.execute(
                "UPDATE shared_entry_v1 SET pinned=?,updated=? WHERE id=?",
                params![pinned, now, id],
            )?;
            if read {
                row["pinned"] = pinned.into();
                row["updatedAt"] = now.into();
                out["entry"] = row;
            }
        }
        Some("removeSharedMemory") => {
            db.execute("DELETE FROM shared_entry_v1 WHERE id=?", [id])?;
            if read {
                out["removed"] = row;
            }
        }
        _ => return Ok(fail("invalid_operation")),
    }
    Ok(out)
}
