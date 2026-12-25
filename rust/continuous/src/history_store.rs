//! L0 storage for a caller-created isolated database. No path discovery or migrations.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy};
use crate::speaker::sanitize_display_name;
use rusqlite::{params, Connection, Error, Result};
use serde_json::Value;

pub(crate) fn init(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS raw_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT NOT NULL,
            group_id TEXT NOT NULL DEFAULT '',
            user_id TEXT NOT NULL DEFAULT '',
            nickname TEXT NOT NULL DEFAULT '',
            text TEXT NOT NULL,
            is_self INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_raw_scope_time ON raw_events(scope, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_raw_group_user ON raw_events(group_id, user_id, created_at DESC);
        CREATE VIRTUAL TABLE IF NOT EXISTS raw_events_fts USING fts5(
            text, nickname, scope UNINDEXED,
            content='raw_events', content_rowid='id', tokenize='unicode61'
        );
        CREATE TRIGGER IF NOT EXISTS trg_raw_events_ai AFTER INSERT ON raw_events BEGIN
            INSERT INTO raw_events_fts(rowid, text, nickname, scope)
            VALUES (new.id, new.text, new.nickname, new.scope);
        END;
        CREATE TRIGGER IF NOT EXISTS trg_raw_events_ad AFTER DELETE ON raw_events BEGIN
            INSERT INTO raw_events_fts(raw_events_fts, rowid, text, nickname, scope)
            VALUES ('delete', old.id, old.text, old.nickname, old.scope);
        END;
        CREATE TRIGGER IF NOT EXISTS trg_raw_events_au AFTER UPDATE ON raw_events BEGIN
            INSERT INTO raw_events_fts(raw_events_fts, rowid, text, nickname, scope)
            VALUES ('delete', old.id, old.text, old.nickname, old.scope);
            INSERT INTO raw_events_fts(rowid, text, nickname, scope)
            VALUES (new.id, new.text, new.nickname, new.scope);
        END;
        CREATE TABLE IF NOT EXISTS member_profiles (
            group_id TEXT NOT NULL,
            user_id TEXT NOT NULL,
            nickname TEXT NOT NULL DEFAULT '',
            summary TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            msg_count INTEGER NOT NULL DEFAULT 0,
            interaction_count INTEGER NOT NULL DEFAULT 0,
            affinity INTEGER NOT NULL DEFAULT 0,
            affinity_locked INTEGER NOT NULL DEFAULT 0,
            last_seen_at INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (group_id, user_id)
        );
        CREATE INDEX IF NOT EXISTS idx_profiles_group_aff
            ON member_profiles(group_id, affinity DESC, last_seen_at DESC);"
    )?;
    tx.commit()
}

pub(crate) fn valid_scope(scope: &str) -> bool {
    matches!(js_trim(scope).split_once(':'), Some(("group" | "private", id))
        if (1..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

fn digits(raw: &Value) -> String {
    if !js_truthy(raw) {
        return String::new();
    }
    js_to_string(raw)
        .chars()
        .filter(char::is_ascii_digit)
        .collect()
}

// Some group cards arrive as a length-delimited NTQQ name inside a UTF-8 string.
fn varint(buf: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut value = 0;
    for shift in (0..28).step_by(7) {
        let byte = *buf.get(pos)?;
        pos += 1;
        value |= usize::from(byte & 127) << shift;
        if byte < 128 {
            return Some((value, pos));
        }
    }
    None
}

fn card_name(s: &str, start: usize) -> Option<&str> {
    let bytes = s.as_bytes();
    let (outer, pos) = varint(bytes, start)?;
    if bytes.get(pos) != Some(&0x12) {
        return None;
    }
    let (size, offset) = varint(bytes, pos + 1)?;
    if size == 0 || offset + size > pos + outer {
        return None;
    }
    s.get(offset..offset + size)
        .filter(|name| !name.contains('\u{fffd}'))
}

pub(crate) fn nickname(raw: &Value) -> String {
    if let Some(s) = raw.as_str().filter(|s| s.bytes().any(|b| b < 32)) {
        let start = usize::from(s.starts_with('\n'));
        if let Some(name) = (0..=start).rev().find_map(|i| card_name(s, i)) {
            return sanitize_display_name(Some(&Value::from(name)));
        }
    }
    sanitize_display_name(Some(raw))
}

fn warm_cap(cfg: &Value) -> i64 {
    if cfg.get("enabled").is_some_and(|v| !js_truthy(v)) {
        return 0;
    }
    cfg.get("passiveWarmupCap")
        .filter(|v| !v.is_null())
        .map(js_to_number)
        .filter(|v| v.is_finite())
        .map_or(24, |v| v.clamp(0.0, 40.0).round() as i64)
}

pub(crate) fn record(db: &Connection, input: &Value) -> Result<()> {
    let scope = js_trim(input["scope"].as_str().unwrap_or_default());
    if !valid_scope(scope) {
        return Err(Error::InvalidParameterName("scope".into()));
    }
    let raw = js_to_string(&input["text"]);
    let text = js_trim(&raw);
    if text.is_empty() {
        return Ok(());
    }
    // JS slice counts UTF-16 units. A split pair becomes U+FFFD on UTF-8 binding.
    let text = String::from_utf16_lossy(&text.encode_utf16().take(600).collect::<Vec<_>>());
    let mut group = digits(&input["groupId"]);
    if group.is_empty() {
        group = scope.strip_prefix("group:").unwrap_or("private").to_owned();
    }
    let name = nickname(&input["nickname"]);
    let mut uid = digits(&input["userId"]);
    if uid.is_empty() && !name.is_empty() {
        uid = format!("name:{name}");
    }
    let ts = ["ts", "now"]
        .into_iter()
        .map(|key| js_to_number(&input[key]))
        .find(|n| n.is_finite() && *n != 0.0)
        .map_or_else(|| chrono::Utc::now().timestamp_millis(), |n| n as i64);
    let own = js_truthy(&input["isSelf"]);
    db.execute(
        "INSERT INTO raw_events(scope, group_id, user_id, nickname, text, is_self, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![scope, group, uid, name, text, own, ts],
    )?;
    if !own && !uid.is_empty() {
        let direct = js_truthy(&input["isDirectToBot"]);
        let cap = warm_cap(&input["affectionConfig"]);
        db.execute(
            "INSERT INTO member_profiles(group_id, user_id, nickname, msg_count, interaction_count,
                                         affinity, last_seen_at, updated_at)
             VALUES (?1, ?2, ?3, 1, ?4, MIN(?5, ?6), ?7, ?7)
             ON CONFLICT(group_id, user_id) DO UPDATE SET
                nickname = CASE WHEN excluded.nickname <> '' THEN excluded.nickname ELSE member_profiles.nickname END,
                msg_count = member_profiles.msg_count + 1,
                interaction_count = member_profiles.interaction_count + excluded.interaction_count,
                affinity = CASE
                    WHEN COALESCE(member_profiles.affinity_locked, 0) = 1 OR member_profiles.affinity < 0
                        OR ?5 <= 0 OR member_profiles.affinity >= ?5 THEN member_profiles.affinity
                    ELSE MIN(?5, member_profiles.affinity + excluded.affinity)
                END,
                last_seen_at = MAX(member_profiles.last_seen_at, excluded.last_seen_at),
                updated_at = excluded.updated_at",
            params![group,uid,name,direct,cap,if direct {3} else {1},ts],
        )?;
    }
    Ok(())
}
