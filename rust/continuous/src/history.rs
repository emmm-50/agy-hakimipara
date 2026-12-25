//! Opt-in L0 database. Only the startup argument selects the path.
use crate::{history_store, js::js_truthy, message};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

const APP_ID: i64 = 0x48434c30; // HCL0
const VERSION: i64 = 1;

pub fn open(path: &Path) -> Result<Connection, Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let local = root.join(".local-rust");
    let directory = local.join("history");
    let filename = path.file_name().ok_or("missing database filename")?;
    let target = directory.join(filename);
    // Bare names resolve only inside this copy's isolated directory.
    if path.components().count() != 1 && std::path::absolute(path)? != target {
        return Err("invalid history path".into());
    }
    if local.canonicalize()? != local {
        return Err("invalid local root".into());
    }
    if !directory.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
    }
    if directory.canonicalize()? != directory {
        return Err("invalid history root".into());
    }
    let created = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&target)
    {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e.into()),
    };
    let metadata = target.symlink_metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err("expected a private regular file".into());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = target.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Ok(m) if !m.is_file() || m.nlink() != 1 => return Err("invalid history sidecar".into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if !created {
        let check = Connection::open_with_flags(&target, flags | OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let app: i64 = check.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = check.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if app != APP_ID || version != VERSION {
            return Err("unrecognized database".into());
        }
    }
    let db = Connection::open_with_flags(&target, flags | OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.pragma_update(None, "temp_store", "MEMORY")?;
    if created {
        history_store::init(&db)?;
        db.pragma_update(None, "user_version", VERSION)?;
        db.pragma_update(None, "application_id", APP_ID)?;
    }
    Ok(db)
}

pub(crate) fn record_incoming(db: &Connection, input: &Value) -> rusqlite::Result<()> {
    let key = input["key"].as_str().unwrap_or_default();
    let msg = input["st"]["unread"]
        .as_array()
        .and_then(|list| list.last());
    let sender = msg
        .and_then(|m| m["sender"].as_str())
        .filter(|&name| name != "私聊")
        .unwrap_or("");
    let plain = &input["turn"]["plain"];
    let text = if js_truthy(plain) {
        plain
    } else {
        &input["textContent"]
    };
    history_store::record(
        db,
        &json!({
            "scope":key, "groupId":key.strip_prefix("group:").unwrap_or(""),
            "userId":crate::route::author(input.get("event")), "nickname":sender,
            "text":text, "isSelf":false, "isDirectToBot":input["quoteTargetIsSelf"],
            "ts":input["now"], "affectionConfig":input["affectionConfig"]
        }),
    )
}

pub(crate) fn record_sent(db: &Connection, input: &Value, output: &Value) -> rusqlite::Result<()> {
    record_sent_rows(
        db,
        input,
        message::confirmed_messages(&input["turn"], &output["result"]["direct"]),
    )
}
pub(crate) fn record_sent_rows(
    db: &Connection,
    input: &Value,
    rows: &[Value],
) -> rusqlite::Result<()> {
    let key = input["key"].as_str().unwrap_or_default();
    let name = input["selfDisplayName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("我");
    for text in rows {
        history_store::record(
            db,
            &json!({
                "scope":key,"groupId":key.strip_prefix("group:").unwrap_or(""),
                "userId":input["selfUserId"],"nickname":name,"text":text,
                "isSelf":true,"ts":input["now"]
            }),
        )?;
    }
    Ok(())
}

// Commit only after the full response has been encoded. Dropping this guard
// rolls back the input row, profile update and any outbound rows together.
pub(crate) fn transaction<'a>(
    input: &Value,
    db: Option<&'a Connection>,
) -> rusqlite::Result<Option<rusqlite::Transaction<'a>>> {
    db.filter(|_| {
        matches!(
            input["op"].as_str(),
            Some(
                "incoming"
                    | "enqueue"
                    | "deliver"
                    | "complete"
                    | "confirm"
                    | "confirmSend"
                    | "appendMemory"
                    | "prepare"
            )
        )
    })
    .map(Connection::unchecked_transaction)
    .transpose()
}
