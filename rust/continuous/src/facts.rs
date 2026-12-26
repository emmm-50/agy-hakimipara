//! Only the isolated sessions database owns these tables. All operations run
//! inside its transaction and take the canonical scope from the session.
mod rank;

use crate::js::{js_to_string, js_trim, safe_seq_i64};
use crate::{context, recall, view::sanitize_str, PreviewCuts};
use hakimi_bm25::fusion::jaccard_bigram;
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS session_facts_v1(
          id INTEGER PRIMARY KEY, scope TEXT NOT NULL, owner_uid TEXT NOT NULL,
          kind TEXT NOT NULL, category TEXT NOT NULL, content TEXT NOT NULL,
          importance INTEGER NOT NULL, hits INTEGER NOT NULL DEFAULT 1,
          archived INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS session_facts_recent_v1 ON session_facts_v1(
          scope, archived, importance DESC, updated_at DESC
        );
        CREATE TABLE IF NOT EXISTS session_group_v1(
          scope TEXT PRIMARY KEY,summary TEXT NOT NULL,updated_at INTEGER NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS session_recall_v1(
          id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,speaker TEXT NOT NULL,
          query TEXT NOT NULL,hits INTEGER NOT NULL,preview TEXT NOT NULL,created INTEGER NOT NULL,
          profiles INTEGER NOT NULL,recent INTEGER NOT NULL,unread INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS session_recall_scope_v1 ON session_recall_v1(scope,id DESC);
        CREATE TABLE IF NOT EXISTS session_impressions_v1(
          scope TEXT NOT NULL, target TEXT NOT NULL, summary TEXT NOT NULL,
          PRIMARY KEY(scope,target)
        ) WITHOUT ROWID;")
}

pub(crate) fn text(v: &Value) -> &str {
    js_trim(v.as_str().unwrap_or_default())
}

pub(crate) fn uid(v: &Value) -> String {
    let s = js_to_string(v);
    if s.len() <= 48 && s.bytes().all(|b| b.is_ascii_digit()) {
        s
    } else {
        String::new()
    }
}

pub(crate) fn bounded(v: &Value, default: i64, min: i64, max: i64) -> i64 {
    v.as_f64()
        .filter(|x| *x != 0.)
        .map_or(default, |x| x.round() as i64)
        .clamp(min, max)
}

// Conservative local filter for synthetic input. No credential lookup.
pub(crate) fn acceptable(s: &str) -> bool {
    if !(4..=500).contains(&s.encode_utf16().count())
        || s.chars()
            .all(|c| "哈啊哦嗯哼啧呃额呵嘿嘻呀哇草艹卧槽牛批6？?！!。.、,~～".contains(c))
        || !s.chars().any(|c| c.is_alphabetic())
    {
        return false;
    }
    !crate::content_guard::sensitive(s)
}

fn add(db: &Connection, input: &Value, appended: bool) -> Result<Value> {
    let scope = text(&input["key"]);
    let content = text(&input["content"]);
    let now = input["now"].as_f64().unwrap_or_default() as i64;
    if !acceptable(content) {
        return Ok(json!({"ok":false,"reason":"rejected_by_quality_gate"}));
    }
    let private = scope.strip_prefix("private:");
    let mut owner = String::new();
    let (kind, category, importance) = if appended {
        (text(&input["category"]), "其他", 3)
    } else {
        owner = uid(&input["ownerUid"]);
        if (!input["ownerUid"].is_null() && input["ownerUid"] != "" && owner.is_empty())
            || private.is_some_and(|id| !owner.is_empty() && owner != id)
            || private.is_none() && !matches!(text(&input["visibility"]), "" | "public")
        {
            return Ok(json!({"ok":false,"reason":"scope_mismatch"}));
        }
        (
            text(&input["kind"]),
            text(&input["category"]),
            bounded(&input["importance"], 3, 1, 5),
        )
    };
    let owner = private.unwrap_or(&owner);
    let mut stmt = db.prepare(
        "SELECT id,content FROM session_facts_v1
        WHERE scope=? AND archived=0 AND owner_uid=? ORDER BY updated_at DESC LIMIT 150",
    )?;
    let mut rows = stmt.query(params![scope, owner])?;
    while let Some(row) = rows.next()? {
        let old: String = row.get(1)?;
        if old == content || jaccard_bigram(&old, content) >= 0.78 {
            let id: i64 = row.get(0)?;
            db.execute("UPDATE session_facts_v1 SET hits=hits+1,importance=max(importance,?),updated_at=? WHERE scope=? AND id=?",params![importance,now,scope,id])?;
            return Ok(json!({"ok":true,"id":id,"merged":true}));
        }
    }
    let label = |s: &str, default: &str, max: usize| {
        if s.is_empty() {
            default.to_owned()
        } else {
            sanitize_str(s).chars().take(max).collect()
        }
    };
    db.execute("INSERT INTO session_facts_v1(scope,owner_uid,kind,category,content,importance,created_at,updated_at)
        VALUES(?,?,?,?,?,?,?,?)",params![scope,owner,label(kind,"fact",24),label(category,"其他",16),content,importance,now,now])?;
    let id = db.last_insert_rowid();
    crate::memory_care::fact_changed(db, scope, id, now)?;
    Ok(json!({"ok":true,"id":id,"merged":false}))
}

pub(crate) fn append(db: &Connection, input: &Value) -> Result<()> {
    let scope = text(&input["key"]);
    if scope.starts_with("group:") && text(&input["category"]) == "memberImpression" {
        let target = text(&input["extra"]["target"]);
        let summary = text(&input["content"]);
        if !target.is_empty() && target.encode_utf16().count() <= 48 && acceptable(summary) {
            db.execute(
                "INSERT INTO session_impressions_v1(scope,target,summary) VALUES(?,?,?)
                ON CONFLICT(scope,target) DO UPDATE SET summary=excluded.summary",
                params![scope, target, summary],
            )?;
        }
    } else {
        add(db, input, true)?;
    }
    Ok(())
}

pub(crate) fn run(db: &Connection, op: &str, input: &Value) -> Result<Value> {
    let scope = text(&input["key"]);
    match op {
        "addFact" => add(db, input, false),
        "archiveFact" | "restoreFact" => {
            let Some(id) = input["id"].as_i64().filter(|id| *id > 0) else {
                return Ok(json!({"ok":false,"reason":"invalid_id"}));
            };
            let archived = op == "archiveFact";
            let changed = db.execute(
                "UPDATE session_facts_v1 SET archived=?1,updated_at=?2
              WHERE scope=?3 AND id=?4 AND archived<>?1",
                params![
                    archived,
                    input["now"].as_f64().unwrap_or_default() as i64,
                    scope,
                    id
                ],
            )?;
            Ok(json!({"ok":changed==1,"id":id}))
        }
        "recallFacts" => {
            let owner = uid(&input["ownerUid"]);
            let rows = rank::recall(
                db,
                input,
                text(&input["query"]),
                &owner,
                bounded(&input["limit"], 6, 1, 20) as usize,
                input,
            )?;
            Ok(json!({"ok":true,"facts":rows}))
        }
        _ => Ok(json!({"ok":false,"error":"unknown_operation"})),
    }
}

pub(crate) fn inject(db: &Connection, input: &mut Value) -> Result<()> {
    let req = &input["contextRequest"];
    let facts = req["recallFacts"] == true && input["canRecallFacts"] == true;
    if !facts && !(req["recallProfiles"] == true && input["canRecallProfiles"] == true) {
        return Ok(());
    }
    let filtered = context::authorized_input(input);
    let st = &filtered["st"];
    let seq = safe_seq_i64(input.get("triggerSeq")).unwrap_or(0);
    let query = recall::context_query(st, seq, &mut PreviewCuts::new(&filtered));
    let recent = st["recentMessages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let speaker = st["unread"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(recent)
        .find(|m| safe_seq_i64(m.get("seq")) == Some(seq))
        .or_else(|| recent.iter().rev().find(|m| m["isSelf"] != true));
    let owner = speaker
        .map(|m| {
            uid(m
                .get("userId")
                .filter(|v| !v.is_null())
                .unwrap_or(&m["senderId"]))
        })
        .unwrap_or_default();
    let (raw, hits) = prompt(db, input, &query, &owner)?;
    if !raw.is_empty() {
        crate::console::memory_admin::record(db, input, &query, &owner, &raw, hits)?;
    }
    input["contextRequest"]["sqliteMemory"] = raw.into();
    Ok(())
}

// Both actual preparation and console preview pass independently authorized
// inputs. This renderer never records a preview as a real recall.
pub(crate) fn prompt(
    db: &Connection,
    input: &Value,
    query: &str,
    owner: &str,
) -> Result<(String, usize)> {
    let req = &input["contextRequest"];
    let facts = req["recallFacts"] == true && input["canRecallFacts"] == true;
    let scope = text(&input["key"]);
    let private = scope.starts_with("private:");
    let rows = if facts {
        rank::recall(db, input, query, owner, 4, req)?
    } else {
        vec![]
    };
    let mut lines = Vec::new();
    if facts && !private {
        if let Some(summary) = crate::console::memory_admin::group_summary(db, scope)? {
            lines.push(format!("- [群摘要] {}", sanitize_str(&summary)));
        }
    }
    for row in rows {
        let id = text(&row["owner_uid"]);
        let tag = if private {
            format!("[私聊] [{id}] ")
        } else if id.is_empty() {
            String::new()
        } else if !owner.is_empty() && owner != id {
            format!("[群友 {id}] ")
        } else {
            format!("[{id}] ")
        };
        lines.push(format!("- {tag}{}", sanitize_str(text(&row["content"]))));
    }
    if let Some(profile) = crate::profiles::prompt(db, input, owner)? {
        lines.push(profile);
    }
    if facts && !private && !owner.is_empty() {
        let summary: Option<String> = db
            .query_row(
                "SELECT summary FROM session_impressions_v1 WHERE scope=? AND target=?",
                params![scope, owner],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(summary) = summary {
            lines.push(format!("- [画像] {owner} · {}", sanitize_str(&summary)));
        }
    }
    let mut raw = String::new();
    if !lines.is_empty() {
        let header = if private {
            "【L1/L2 私聊与跨场景记忆召回】"
        } else {
            "【L1/L2 分层长期记忆召回】"
        };
        raw = format!("{header}\n{}", lines.join("\n"));
        let max = bounded(&req["injectMaxChars"], 420, 150, 1200) as usize;
        if raw.encode_utf16().count() > max {
            let mut units = 0;
            raw = raw
                .chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units < max
                })
                .collect();
            raw.push('…');
        }
    }
    Ok((raw, lines.len()))
}
