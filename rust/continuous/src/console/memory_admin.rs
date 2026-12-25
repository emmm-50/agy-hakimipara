//! The host resolves the session and authorizes each scope before projection.
//! Only named fields from the console are copied, never permissions or policy.
mod recall;
mod shared;
use crate::{facts, ledger};
pub(crate) use recall::{aggregate_recalls, recall_scopes, record};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};

pub(crate) fn permission(op: &str) -> Option<&'static str> {
    Some(match op {
        "adminSharedList" => "canReadSharedMemory",
        "adminSharedConfig" | "adminSharedUpsert" | "adminSharedUpdate" | "adminSharedDelete"
        | "adminSharedClear" => "canWriteSharedMemory",
        "adminGroupDetail" | "adminPreview" | "adminRecalls" => "canRecallFacts",
        "adminGroupSummary" => "canMaintainFacts",
        _ => return None,
    })
}

pub(crate) fn project(input: &Value) -> Option<std::result::Result<Value, &'static str>> {
    let (method, path, args) = match super::params(input) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    let (op, fields): (&str, &[&str]) = match (method, path) {
        ("GET", "/api/shared-memory/admin/list") => (
            "adminSharedList",
            &["visibility", "category", "keyword", "limit"],
        ),
        ("POST", "/api/shared-memory/admin/config") => ("adminSharedConfig", &["config"]),
        ("POST", "/api/shared-memory/admin/upsert") => (
            "adminSharedUpsert",
            &["visibility", "category", "content", "pinned"],
        ),
        ("POST", "/api/shared-memory/admin/update") => (
            "adminSharedUpdate",
            &["id", "visibility", "category", "content", "pinned"],
        ),
        ("POST", "/api/shared-memory/admin/delete") => ("adminSharedDelete", &["id"]),
        ("POST", "/api/shared-memory/admin/clear") => {
            ("adminSharedClear", &["visibility", "category"])
        }
        ("GET", "/api/memory-v2/group-detail") => ("adminGroupDetail", &[]),
        ("POST", "/api/memory-v2/group-summary") => ("adminGroupSummary", &["summary"]),
        ("GET", "/api/memory-v2/preview") => ("adminPreview", &["query", "speakerId", "mode"]),
        ("GET", "/api/memory-v2/recalls") => ("adminRecalls", &["limit"]),
        _ => return None,
    };
    if !allowed(input, op) {
        return Some(Err("console_denied"));
    }
    let mut out = json!({"op":op});
    for k in [
        "key",
        "now",
        "policy",
        "enabled",
        "paused",
        "sessionAllowed",
        "canUseConsole",
        "canReadSharedMemory",
        "canWriteSharedMemory",
        "canRecallFacts",
        "canMaintainFacts",
        "canRecallProfiles",
        "canReadHistory",
        "canReadRecent",
        "canReadUnread",
        "sharedPublicApproved",
        "previewPrivateKey",
        "affectionConfig",
    ] {
        if let Some(v) = input.get(k) {
            out[k] = v.clone();
        }
    }
    for &k in fields {
        if let Some(v) = args.get(k) {
            out[k] = v.clone();
        }
    }
    if op == "adminSharedConfig" && args.get("config").is_none() {
        out["config"] = args.clone();
    }
    if op == "adminPreview" {
        out["contextRequest"] = json!({"recallFacts":true,"recallProfiles":input["canRecallProfiles"]==true,
            "injectMaxChars":input["contextRequest"]["injectMaxChars"],"localVector":input["contextRequest"]["localVector"]==true});
    }
    Some(Ok(out))
}

fn allowed(input: &Value, op: &str) -> bool {
    input["canUseConsole"] == true
        && permission(op).is_some_and(|p| input[p] == true)
        && (!op.starts_with("adminShared")
            || (input["canReadSharedMemory"] == true && ledger::owner(input)))
        && (op != "adminRecalls" || input["canReadHistory"] == true)
}

fn fail(reason: &str) -> Value {
    json!({"ok":false,"error":reason})
}

pub(crate) fn run(db: &Connection, input: &Value) -> Result<Value> {
    let op = facts::text(&input["op"]);
    if !allowed(input, op) {
        return Ok(fail("console_denied"));
    }
    let key = facts::text(&input["key"]);
    match op {
        "adminRecalls" => recall::list(db, input),
        "adminPreview" => recall::preview(db, input),
        "adminGroupDetail" | "adminGroupSummary" if !key.starts_with("group:") => {
            Ok(fail("scope_mismatch"))
        }
        "adminGroupDetail" => detail(db, key),
        "adminGroupSummary" => {
            let Some(summary) = input["summary"].as_str() else {
                return Ok(fail("invalid_summary"));
            };
            let summary = crate::session_memory::clip(
                &crate::view::sanitize_str(summary)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                400,
            );
            if crate::content_guard::sensitive(&summary) {
                return Ok(fail("content_blocked"));
            }
            facts::init(db)?;
            db.execute("INSERT INTO session_group_v1(scope,summary,updated_at) VALUES(?,?,?)
                ON CONFLICT(scope) DO UPDATE SET summary=excluded.summary,updated_at=excluded.updated_at",
                params![key,summary,input["now"].as_i64()])?;
            Ok(json!({"ok":true}))
        }
        _ => shared::run(db, input),
    }
}

pub(crate) fn group_summary(db: &Connection, key: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT summary FROM session_group_v1 WHERE scope=? AND summary<>''",
        [key],
        |r| r.get(0),
    )
    .optional()
}

fn detail(db: &Connection, key: &str) -> Result<Value> {
    facts::init(db)?;
    let (summary, at) = db
        .query_row(
            "SELECT summary,updated_at FROM session_group_v1 WHERE scope=?",
            [key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let mut out = json!({"ok":true,"scope":key,"summary":summary,"updatedAt":at});
    let mut stmt = db.prepare(
        "SELECT id,owner_uid,kind,category,content,importance,hits,created_at,updated_at
        FROM session_facts_v1 WHERE scope=?1 AND archived=?2
        ORDER BY CASE WHEN ?2=0 THEN importance END DESC,updated_at DESC,id DESC LIMIT ?3",
    )?;
    for (flag, name, limit) in [(0, "facts", 120), (1, "archivedFacts", 80)] {
        let items=stmt.query_map(params![key,flag,limit],|r|Ok(json!({"scope":key,"visibility":"public","archived":flag,
            "id":r.get::<_,i64>(0)?,"owner_uid":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,
            "category":r.get::<_,String>(3)?,"content":r.get::<_,String>(4)?,"importance":r.get::<_,i64>(5)?,
            "hits":r.get::<_,i64>(6)?,"created_at":r.get::<_,i64>(7)?,"updated_at":r.get::<_,i64>(8)?})))?.collect::<Result<Vec<_>>>()?;
        out[name] = items.into();
    }
    Ok(out)
}
