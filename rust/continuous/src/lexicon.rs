//! Scope-bound local suggestions, human review, and prompt projection. All
//! identities and grants are supplied by the host, never taken from args.
mod admin;
mod extract;
mod store;
use crate::{
    facts::{bounded, text},
    session_memory::clip,
};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde_json::{json, Value};
use store::*;

fn error(reason: &str) -> Value {
    json!({"ok":false,"error":reason})
}
fn cap(style: bool) -> usize {
    if style {
        300
    } else {
        2000
    }
}
fn now(input: &Value) -> i64 {
    input["now"]
        .as_i64()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
}
fn allowed(input: &Value, flag: &str) -> bool {
    input[flag] == true && input["policy"][flag] != false && input["sessionAllowed"] != false
}
fn clean(v: &Value, len: usize) -> String {
    let s = crate::view::sanitize_str(text(v));
    if crate::content_guard::sensitive(&s) || s.to_lowercase().contains("[cq:") {
        return String::new();
    }
    clip(&s.split_whitespace().collect::<Vec<_>>().join(" "), len)
}
fn row(raw: &Value, scope: &str, style: bool, stamp: i64) -> Option<Value> {
    let mut r = if style {
        let sit = clean(&raw["situation"], 48);
        let expr = clean(&raw["expression"], 90);
        if sit.is_empty() || expr.is_empty() {
            return None;
        }
        let status = match text(&raw["status"]) {
            "approved" => "approved",
            "rejected" => "rejected",
            _ => "pending",
        };
        json!({"situation":sit,"expression":expr,"sample":clean(&raw["sample"],80),"status":status})
    } else {
        let word = clean(&raw["content"], 50);
        if word.is_empty() {
            return None;
        }
        let meaning = clean(&raw["meaning"], 300);
        let status = match text(&raw["status"]) {
            "confirmed" if !meaning.is_empty() => "confirmed",
            "rejected" => "rejected",
            _ => "candidate",
        };
        json!({"content":word,"meaning":meaning,"usage":clean(&raw["usage"],300),"example":clean(&raw["example"],300),"risk":clean(&raw["risk"],300),"status":status,"count":raw["count"].as_u64().unwrap_or(0).min(1_000_000)})
    };
    r["scope"] = scope.into();
    r["createdAt"] = stamp.into();
    r["updatedAt"] = stamp.into();
    r["source"] = match text(&raw["source"]) {
        "manual" => "manual",
        "ai" => "ai",
        _ => "auto",
    }
    .into();
    Some(r)
}
fn public(row: &Value) -> Value {
    let mut v = row.clone();
    for k in ["scope", "evidence", "sources", "sample"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v
}
/// Import each unique term once. Removed or rejected entries must not be
/// restored from the original settings after a process restart.
pub fn seed(db: &Connection, config: &Value) -> Result<()> {
    let tx = if db.is_autocommit() {
        Some(db.unchecked_transaction()?)
    } else {
        None
    };
    init(db)?;
    for (style, field) in [(true, "groupStyleEntries"), (false, "slangEntries")] {
        for item in config[field]
            .as_array()
            .into_iter()
            .flatten()
            .take(cap(style))
        {
            let raw = text(&item["scope"]);
            let normalized;
            let scope = if !style
                && raw.is_empty()
                && (item["scope"].is_null() || item["scope"].is_string())
            {
                "global"
            } else if style && !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
                normalized = format!("group:{raw}");
                &normalized
            } else {
                raw
            };
            if !(scope == "global" && !style
                || crate::sessions::canonical(scope).as_deref() == Some(scope)
                    && (!style || scope.starts_with("group:")))
            {
                continue;
            }
            let Some(mut entry) = row(item, scope, style, item["updatedAt"].as_i64().unwrap_or(0))
            else {
                continue;
            };
            use sha2::{Digest, Sha256};
            let token = format!("seed:{:x}", Sha256::digest(term(&entry, style).as_bytes()));
            if get(db, scope, style, &token)? == true {
                continue;
            }
            if existing(db, scope, style, &entry)?.is_none()
                && count(db, scope, style)? < cap(style)
            {
                save(db, style, &mut entry)?
            }
            set(db, scope, style, &token, &true.into())?;
        }
    }
    if let Some(tx) = tx {
        tx.commit()?
    }
    Ok(())
}

fn settings(db: &Connection, input: &Value, style: bool) -> Result<Value> {
    let base = &input[if style {
        "groupStyleConfig"
    } else {
        "slangConfig"
    }];
    let mut cfg = if style {
        json!({"enabled":true,"maxInjectItems":6,"maxInjectChars":220})
    } else {
        json!({"enabled":false,"autoExtract":false,"extractMinMessages":30,"extractCooldownMs":1800000,"injectMax":8})
    };
    let default = get(db, "", style, "config")?;
    let key = text(&input["key"]);
    let custom = if key.is_empty() {
        Value::Null
    } else {
        get(db, key, style, "config")?
    };
    for (k, v) in cfg.as_object_mut().unwrap() {
        if let Some(next) = custom
            .get(k)
            .or_else(|| default.get(k))
            .or_else(|| base.get(k))
        {
            if v.is_boolean() && next.is_boolean() || v.is_number() && next.is_u64() {
                *v = next.clone()
            }
        }
    }
    Ok(cfg)
}
pub fn inject(db: &Connection, input: &mut Value) -> Result<()> {
    let key = text(&input["key"]).to_owned();
    if crate::sessions::canonical(&key).as_deref() != Some(key.as_str()) {
        return Ok(());
    }
    for (style, flag, field, config, status) in [
        (
            true,
            "canReadGroupStyle",
            "groupStyleEntries",
            "groupStyleConfig",
            "approved",
        ),
        (
            false,
            "canReadSlang",
            "slangEntries",
            "slangConfig",
            "confirmed",
        ),
    ] {
        input[field] = json!([]);
        if !allowed(input, flag) || style && !key.starts_with("group:") {
            continue;
        }
        input[config] = settings(db, input, style)?;
        if input[config]["enabled"] != true {
            continue;
        }
        let limit = if style { 12 } else { 30 };
        let mut rows = list(db, &key, style, status, !style, limit)?;
        for r in &mut rows {
            r.as_object_mut().unwrap().remove("evidence");
        }
        input[field] = Value::Array(rows);
    }
    Ok(())
}

pub fn auto_extract(db: &Connection, input: &Value) -> Result<()> {
    let key = text(&input["key"]);
    if !key.starts_with("group:")
        || crate::sessions::canonical(key).as_deref() != Some(key)
        || !allowed(input, "canReadHistory")
        || !allowed(input, "canManageSlang")
        || input["paused"] == true
    {
        return Ok(());
    }
    let cfg = settings(db, input, false)?;
    if cfg["enabled"] == true && cfg["autoExtract"] == true {
        let tx = if db.is_autocommit() {
            Some(db.unchecked_transaction()?)
        } else {
            None
        };
        extract::run(db, key, false, now(input), &cfg, true)?;
        if let Some(tx) = tx {
            tx.commit()?
        }
    }
    Ok(())
}

fn submit(db: &Connection, key: &str, args: &Value, stamp: i64) -> Result<Value> {
    let content = text(&args["content"]);
    if content.is_empty() || content.encode_utf16().count() > 50 {
        return Ok(error("invalid_slang"));
    }
    let Some(mut entry) = row(&json!({"content":content,"source":"ai"}), key, false, stamp) else {
        return Ok(error("invalid_slang"));
    };
    let old = existing(db, key, false, &entry)?;
    let duplicate = old.is_some();
    if let Some(existing) = old {
        if existing["status"] == "rejected" {
            return Ok(error("slang_rejected"));
        }
        if existing["status"] == "confirmed" {
            return Ok(
                json!({"ok":true,"duplicate":true,"status":"confirmed","entry":public(&existing)}),
            );
        }
        entry = existing;
    } else if count(db, key, false)? >= cap(false) {
        return Ok(error("lexicon_full"));
    }
    let mut times: Vec<i64> = get(db, key, false, "submissions")?
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter(|t| stamp.saturating_sub(*t) < 3600000)
        .collect();
    if times.len() >= 10
        || times
            .iter()
            .filter(|&&t| stamp.saturating_sub(t) < 60000)
            .count()
            >= 2
    {
        return Ok(error("slang_rate_limited"));
    }
    let context = clean(&args["context"], 80);
    if !context.is_empty() {
        if !entry["evidence"].is_array() {
            entry["evidence"] = json!([])
        }
        let rows = entry["evidence"].as_array_mut().unwrap();
        if rows.len() >= 20 {
            rows.remove(0);
        }
        rows.push(json!({"text":context,"time":stamp}));
    }
    entry["count"] = entry["count"]
        .as_i64()
        .unwrap_or(0)
        .saturating_add(1)
        .into();
    entry["updatedAt"] = stamp.into();
    save(db, false, &mut entry)?;
    times.push(stamp);
    set(db, key, false, "submissions", &json!(times))?;
    Ok(json!({"ok":true,"duplicate":duplicate,"status":"candidate","entry":public(&entry)}))
}

pub fn handle(
    db: &Connection,
    input: &Value,
    path: &str,
    method: &str,
    args: &Value,
) -> Result<Value> {
    let key = text(&input["key"]);
    if (!key.is_empty() && crate::sessions::canonical(key).as_deref() != Some(key))
        || ["scope", "key", "sessionKey"]
            .iter()
            .any(|k| args.get(*k).is_some_and(|v| v != key))
    {
        return Ok(error("scope_mismatch"));
    }
    let tx = if db.is_autocommit() {
        Some(db.unchecked_transaction()?)
    } else {
        None
    };
    let result = match (method, path) {
        ("GET", "/api/socialV2/slang/query")
            if !key.is_empty() && allowed(input, "canReadSlang") =>
        {
            let cfg = settings(db, input, false)?;
            if cfg["enabled"] != true {
                return Ok(error("slang_disabled"));
            }
            let q = text(&args["q"]).to_lowercase();
            let limit = bounded(&cfg["injectMax"], 8, 1, 30) as usize;
            let entries: Vec<_> = list(db, key, false, "confirmed", true, limit)?
                .iter()
                .filter(|v| {
                    ["content", "meaning", "usage", "example"]
                        .iter()
                        .any(|k| text(&v[*k]).to_lowercase().contains(&q))
                })
                .map(public)
                .collect();
            Ok(json!({"ok":true,"key":key,"total":entries.len(),"entries":entries}))
        }
        ("POST", "/api/socialV2/slang/submit")
            if !key.is_empty() && allowed(input, "canSubmitSlang") =>
        {
            if settings(db, input, false)?["enabled"] != true {
                return Ok(error("slang_disabled"));
            }
            let mut result = submit(db, key, args, now(input))?;
            if !allowed(input, "canReadSlang") {
                result.as_object_mut().unwrap().remove("entry");
            }
            Ok(result)
        }
        _ if allowed(input, "canUseConsole") => admin::handle(db, input, path, method, args),
        _ => Ok(error("tool_denied")),
    }?;
    if let Some(tx) = tx {
        if result["ok"] == true {
            tx.commit()?
        }
    }
    Ok(result)
}
