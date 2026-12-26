//! Explicit, offline import of a closed Node snapshot. No discovery outside
//! import/<batch>, no ATTACH, no execution of source DDL or saved actions.
mod memory;
mod state;
mod usage;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;
const DB: &str = "memory-v2.sqlite";
const FILES: [&str; 6] = [
    DB,
    "social-v2.json",
    "shared-memory.json",
    "token-usage.jsonl",
    "reminders.json",
    "feedback.json",
];
type Stats = BTreeMap<&'static str, u64>;
fn count(stats: &mut Stats, k: &'static str) {
    *stats.entry(k).or_default() += 1;
}
fn scope(raw: &str) -> bool {
    crate::sessions::canonical(raw).as_deref() == Some(raw)
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn required<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    Ok(v[k]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("legacy_missing_field")?)
}
fn number(v: &Value, k: &str) -> R<i64> {
    Ok(v[k].as_i64().ok_or("legacy_invalid_number")?)
}
// Old message bodies can contain a path or credential-shaped fragment.
// Preserve chronology and IDs, but never carry such text into a new prompt.
fn redact_text(v: &mut Value, stats: &mut Stats) {
    if v.is_string() && safe(v).is_err() {
        *v = "（迁移时已隐去敏感内容）".into();
        count(stats, "redactedTextFields");
    }
}
fn safe(v: &Value) -> R {
    match v {
        Value::String(s)
            if crate::sensitive_text(s)
                || s.contains('\0')
                || s.contains("-----BEGIN PRIVATE KEY")
                || s.contains("-----BEGIN OPENSSH PRIVATE KEY") =>
        {
            return Err("legacy_sensitive_data".into())
        }
        Value::Array(a) => {
            for item in a {
                safe(item)?
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                if matches!(
                    k.to_ascii_lowercase().as_str(),
                    "token"
                        | "agenttoken"
                        | "apikey"
                        | "api_key"
                        | "authorization"
                        | "cookie"
                        | "password"
                        | "secret"
                        | "access_token"
                        | "refresh_token"
                ) || crate::sensitive_text(k)
                {
                    return Err("legacy_sensitive_data".into());
                }
                safe(x)?
            }
        }
        _ => (),
    }
    Ok(())
}
fn archive(dest: &Connection, stats: &mut Stats, kind: &'static str, v: &Value) -> R {
    safe(v)?;
    dest.prepare("INSERT INTO legacy_archive_v1(kind,payload) VALUES(?,?)")?
        .execute(params![kind, v.to_string()])?;
    count(stats, "archivedRows");
    count(stats, kind);
    Ok(())
}

fn batch(source: &Path) -> R<PathBuf> {
    let base = crate::data_root().join("import");
    let mut components = source
        .strip_prefix(&base)
        .map_err(|_| "invalid_import_directory")?
        .components();
    if !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
        || source.canonicalize()? != source
        || !source.is_dir()
    {
        return Err("invalid_import_directory".into());
    }
    let state = source.join("state");
    if state.try_exists()? {
        if state.canonicalize()? != state
            || !state.is_dir()
            || FILES.iter().any(|name| source.join(name).exists())
        {
            return Err("invalid_import_state_directory".into());
        }
        Ok(state)
    } else {
        Ok(source.to_owned())
    }
}

fn file(path: &Path) -> R<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        return Err("invalid_import_file".into());
    }
    Ok(f)
}
fn snapshot(root: &Path) -> R<(String, Vec<&'static str>)> {
    let mut files = vec![];
    let mut hash = Sha256::new();
    for e in fs::read_dir(root)? {
        let e = e?;
        let m = e.metadata()?;
        if m.is_symlink() || m.is_file() && m.nlink() != 1 {
            return Err("invalid_import_link".into());
        }
        let name = e.file_name();
        if matches!(
            name.to_str(),
            Some("memory-v2.sqlite-wal" | "memory-v2.sqlite-journal")
        ) && m.len() != 0
        {
            return Err("legacy_snapshot_not_checkpointed".into());
        }
    }
    for name in FILES {
        let path = root.join(name);
        if !path.try_exists()? {
            continue;
        }
        let mut f = file(&path)?;
        let n = f.metadata()?.len();
        if name != DB && n > 256 << 20 {
            return Err("legacy_json_too_large".into());
        }
        hash.update(name.as_bytes());
        hash.update(n.to_be_bytes());
        let mut buffer = [0; 65536];
        loop {
            let n = f.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        files.push(name);
    }
    if files.is_empty() {
        return Err("empty_import_snapshot".into());
    }
    Ok((format!("{:x}", hash.finalize()), files))
}
fn read_only(path: &Path) -> R<Connection> {
    let uri = path
        .to_str()
        .ok_or("invalid_import_path")?
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let db = Connection::open_with_flags(
        format!("file:{uri}?mode=ro&immutable=1"),
        OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;PRAGMA temp_store=MEMORY;")?;
    Ok(db)
}

fn initialize(db: &Connection) -> R {
    crate::profiles::init(db)?;
    crate::facts::init(db)?;
    crate::memory_care::init(db)?;
    crate::usage_records::init(db)?;
    crate::session_store::init(db)?;
    crate::ledger::init(db)?;
    crate::reminders::init(db)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS console_feedback_v1(
        id TEXT PRIMARY KEY,scope TEXT NOT NULL,level TEXT NOT NULL,message TEXT NOT NULL,time TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS legacy_archive_v1(id INTEGER PRIMARY KEY,kind TEXT NOT NULL,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS legacy_import_v1(id INTEGER PRIMARY KEY CHECK(id=1),digest TEXT NOT NULL,report TEXT NOT NULL);")?;
    Ok(())
}
fn apply(source: &Path, dest: &Connection) -> R<Value> {
    let root = batch(source)?;
    let (digest, files) = snapshot(&root)?;
    let tx = dest.unchecked_transaction()?;
    initialize(&tx)?;
    let prior = tx
        .query_row(
            "SELECT digest,report FROM legacy_import_v1 WHERE id=1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((previous, report)) = prior {
        if previous != digest {
            return Err("legacy_import_source_changed".into());
        }
        let mut report: Value = serde_json::from_str(&report)?;
        report["alreadyImported"] = true.into();
        report["snapshotId"] = digest.into();
        return Ok(report);
    }
    for table in [
        "raw_events",
        "member_profiles",
        "profile_details_v1",
        "affection_logs_v1",
        "affection_eval_v1",
        "session_facts_v1",
        "session_group_v1",
        "session_relations_v1",
        "session_conflicts_v1",
        "session_vectors_v1",
        "session_fact_meta_v1",
        "session_care_log_v1",
        "session_recall_v1",
        "session_impressions_v1",
        "session_state_v1",
        "shared_entry_v1",
        "shared_rate_v1",
        "usage_turn_v1",
        "console_reminders_v1",
        "console_feedback_v1",
        "legacy_archive_v1",
    ] {
        if tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err("legacy_destination_not_empty".into());
        }
    }
    let mut stats = Stats::new();
    let mut report = json!({"ok":true,"alreadyImported":false,"files":files,"snapshotId":digest});
    for name in &files {
        let path = root.join(name);
        match *name {
            DB => memory::copy(&read_only(&path)?, &tx, &mut stats)?,
            "token-usage.jsonl" => usage::copy(file(&path)?, &tx, &mut stats)?,
            _ => {
                let mut contents = String::new();
                file(&path)?
                    .take((256 << 20) + 1)
                    .read_to_string(&mut contents)?;
                let value: Value = serde_json::from_str(contents.trim_start_matches('\u{feff}'))?;
                state::copy(name, value, &tx, &mut stats, &mut report)?;
            }
        }
    }
    if snapshot(&root)?.0 != digest {
        return Err("legacy_snapshot_changed".into());
    }
    report["counts"] = json!(stats);
    tx.execute(
        "INSERT INTO legacy_import_v1 VALUES(1,?,?)",
        params![digest, report.to_string()],
    )?;
    tx.commit()?;
    Ok(report)
}

// Only stable error codes leave this boundary; malformed rows are never echoed.
fn import_error(e: Box<dyn std::error::Error>) -> String {
    if e.is::<rusqlite::Error>() {
        "legacy_sqlite_error".into()
    } else if e.is::<io::Error>() {
        "legacy_snapshot_unavailable".into()
    } else if e.is::<serde_json::Error>() {
        "legacy_invalid_json".into()
    } else {
        e.to_string()
    }
}

/// Read the same source fingerprint as import, without opening a destination.
/// Only a validated batch with no supported state files is configuration-only.
pub fn snapshot_id(source: &Path) -> Result<Option<String>, String> {
    let root = batch(source).map_err(import_error)?;
    match snapshot(&root).map_err(import_error) {
        Ok((digest, _)) => Ok(Some(digest)),
        Err(code) if code == "empty_import_snapshot" => Ok(None),
        Err(code) => Err(code),
    }
}

/// The destination must be opened by open_history before any workers start.
pub fn import(source: &Path, dest: &Connection) -> Result<Value, String> {
    apply(source, dest).map_err(import_error)
}

/// Check provenance without creating a schema or touching the old snapshot.
/// The marker identifies the imported snapshot, not the evolving live rows.
pub fn verify_import(dest: &Connection, id: &str) -> Result<(), String> {
    if id.len() != 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("legacy_invalid_snapshot_id".into());
    }
    if !dest
        .table_exists(None, "legacy_import_v1")
        .map_err(|_| "legacy_import_check_failed")?
    {
        return Err("legacy_import_missing".into());
    }
    let stored = dest
        .query_row(
            "SELECT digest FROM main.legacy_import_v1 WHERE id=1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| "legacy_import_check_failed")?
        .ok_or("legacy_import_missing")?;
    if stored != id {
        return Err("legacy_import_mismatch".into());
    }
    Ok(())
}
