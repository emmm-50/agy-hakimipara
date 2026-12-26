use super::*;

fn review(
    db: &Connection,
    scope: &str,
    style: bool,
    id: &str,
    action: &str,
    args: &Value,
    stamp: i64,
) -> Result<Value> {
    let Some(mut entry) = one(db, scope, style, id)? else {
        return Ok(error("entry_not_found"));
    };
    if action == "delete" {
        remove(db, scope, style, id)?;
        return Ok(json!({"ok":true,"removed":entry}));
    }
    if !style {
        for (field, limit) in [
            ("content", 50),
            ("meaning", 300),
            ("usage", 300),
            ("example", 300),
            ("risk", 300),
        ] {
            if let Some(v) = args.get(field) {
                entry[field] = clean(v, limit).into();
            }
        }
        if text(&entry["content"]).is_empty() {
            return Ok(error("empty_slang"));
        }
        if existing(db, scope, false, &entry)?.is_some_and(|r| r["id"] != id) {
            return Ok(error("duplicate_entry"));
        }
    }
    let status = match (style, action) {
        (true, "approve") => "approved",
        (true, "pending") => "pending",
        (_, "reject") => "rejected",
        (false, "confirm") => "confirmed",
        (false, "candidate") => "candidate",
        (false, "edit") => text(args.get("status").unwrap_or(&entry["status"])),
        _ => return Ok(error("invalid_review_action")),
    };
    if !style && !matches!(status, "candidate" | "confirmed" | "rejected") {
        return Ok(error("invalid_status"));
    }
    if status == "confirmed" && text(&entry["meaning"]).is_empty() {
        return Ok(error("meaning_required"));
    }
    let status = status.to_owned();
    entry["status"] = status.into();
    entry["updatedAt"] = stamp.into();
    save(db, style, &mut entry)?;
    Ok(if style {
        json!({"ok":true,"item":entry})
    } else {
        json!({"ok":true,"entry":entry})
    })
}

fn batch(db: &Connection, scope: &str, path: &str, args: &Value, stamp: i64) -> Result<Value> {
    if path == "/api/slang/clear" {
        let status = text(&args["status"]);
        if !matches!(status, "" | "candidate" | "confirmed" | "rejected")
            || args.get("status").is_some_and(|v| !v.is_string())
        {
            return Ok(error("invalid_status"));
        }
        let n = db.execute(
            "DELETE FROM lexicon_v1 WHERE scope=?1 AND style=0 AND (?2='' OR status=?2)",
            params![scope, status],
        )?;
        return Ok(json!({"ok":true,"removedCount":n}));
    }
    let Some(ids) = args["ids"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 2000)
    else {
        return Ok(error("invalid_entry_ids"));
    };
    let mut n = 0;
    let mut skipped = vec![];
    for id in ids.iter().map(text) {
        let Some(mut entry) = one(db, scope, false, id)? else {
            continue;
        };
        if path == "/api/slang/batch-delete" {
            n += remove(db, scope, false, id)?;
            continue;
        }
        let confirm = path == "/api/slang/batch-confirm";
        if confirm && (entry["status"] != "candidate" || text(&entry["meaning"]).is_empty()) {
            if skipped.len() < 20 {
                skipped.push(json!({"id":id,"reason":"candidate_with_meaning_required"}))
            }
            continue;
        }
        entry["status"] = if confirm { "confirmed" } else { "rejected" }.into();
        entry["updatedAt"] = stamp.into();
        save(db, false, &mut entry)?;
        n += 1;
    }
    let mut out = json!({"ok":true,"skippedCount":ids.len()-n,"skipped":skipped});
    out[match path {
        "/api/slang/batch-confirm" => "confirmedCount",
        "/api/slang/batch-reject" => "rejectedCount",
        _ => "removedCount",
    }] = n.into();
    Ok(out)
}
fn style_list(db: &Connection, key: &str, status: &str, config: &Value) -> Result<Value> {
    let mut items = list(db, key, true, "", false, cap(true))?;
    let mut stats = json!({"total":items.len(),"approved":0,"pending":0,"rejected":0});
    for item in &items {
        let k = text(&item["status"]);
        stats[k] = (stats[k].as_u64().unwrap_or_default() + 1).into()
    }
    if !status.is_empty() {
        items.retain(|v| v["status"] == status)
    }
    let groups = if let Some(id) = key.strip_prefix("group:") {
        json!([{"key":key,"kind":"group","id":id,"displayName":id,"label":key}])
    } else {
        json!([])
    };
    Ok(json!({"ok":true,"config":config,"stats":stats,"items":items,"groups":groups}))
}
fn configure(
    db: &Connection,
    key: &str,
    style: bool,
    mut cfg: Value,
    args: &Value,
) -> Result<Value> {
    let args = args.get("config").unwrap_or(args);
    let Some(obj) = args.as_object() else {
        return Ok(error("invalid_lexicon_config"));
    };
    for (k, v) in obj {
        if matches!(k.as_str(), "key" | "scope" | "sessionKey" | "groupId") {
            continue;
        }
        if k == "autoResearch" && v == false {
            continue;
        }
        if cfg.get(k).is_none() {
            return Ok(error("unsupported_lexicon_setting"));
        }
        if cfg[k].is_boolean() {
            if !v.is_boolean() {
                return Ok(error("invalid_lexicon_config"));
            }
            cfg[k] = v.clone()
        } else {
            let (min, max) = match k.as_str() {
                "injectMax" => (1, 30),
                "maxInjectItems" => (1, 12),
                "maxInjectChars" => (80, 480),
                "extractCooldownMs" => (1000, 86_400_000),
                "extractMinMessages" => (3, 200),
                _ => return Ok(error("invalid_lexicon_config")),
            };
            let Some(n) = v.as_u64() else {
                return Ok(error("invalid_lexicon_config"));
            };
            cfg[k] = n.clamp(min, max).into()
        }
    }
    set(db, key, style, "config", &cfg)?;
    Ok(json!({"ok":true,"config":cfg}))
}

pub(super) fn handle(
    db: &Connection,
    input: &Value,
    path: &str,
    method: &str,
    args: &Value,
) -> Result<Value> {
    let style = path == "/api/group-styles" || path.starts_with("/api/group-styles/");
    if !style && path != "/api/slang" && !path.starts_with("/api/slang/") {
        return Ok(error("unknown_lexicon_route"));
    }
    if !allowed(
        input,
        if style {
            "canManageGroupStyle"
        } else {
            "canManageSlang"
        },
    ) {
        return Ok(error("console_denied"));
    }
    let cfg = settings(db, input, style)?;
    let key = text(&input["key"]);
    let scope = if key.is_empty() { "global" } else { key };
    let stamp = now(input);
    if style && !key.is_empty() && !key.starts_with("group:") {
        return Ok(error("group_required"));
    }
    if method == "POST" && matches!(path, "/api/group-styles/config" | "/api/slang/config") {
        return configure(db, key, style, cfg, args);
    }
    if style && !key.starts_with("group:") && !(key.is_empty() && method == "GET") {
        return Ok(error("group_required"));
    }
    match (method, path) {
        ("GET", "/api/group-styles") => style_list(db, key, text(&args["status"]), &cfg),
        ("GET", "/api/slang") => {
            let entries = list(db, scope, false, text(&args["status"]), false, cap(false))?;
            Ok(json!({"ok":true,"entries":entries,"config":cfg,"writable":true}))
        }
        ("POST", "/api/group-styles/learn" | "/api/slang/extract") => {
            if cfg["enabled"] != true
                || !key.starts_with("group:")
                || !allowed(input, "canReadHistory")
            {
                return Ok(error("extraction_denied"));
            }
            let mut result = extract::run(db, scope, style, stamp, &cfg, false)?;
            if style && result["ok"] == true {
                let listing = style_list(db, key, "", &cfg)?;
                result["stats"] = listing["stats"].clone();
                result["items"] = listing["items"].clone();
            }
            Ok(result)
        }
        ("POST", "/api/group-styles/add" | "/api/slang") => {
            let Some(mut entry) = row(args, scope, style, stamp) else {
                return Ok(error("invalid_entry"));
            };
            entry["source"] = "manual".into();
            if style {
                entry["status"] = if args["autoApprove"] == true {
                    "approved"
                } else {
                    "pending"
                }
                .into()
            } else {
                entry["count"] = 0.into();
                entry["status"] =
                    if args["status"] == "candidate" || text(&entry["meaning"]).is_empty() {
                        "candidate"
                    } else {
                        "confirmed"
                    }
                    .into()
            }
            if existing(db, scope, style, &entry)?.is_some() {
                return Ok(error("duplicate_entry"));
            }
            if count(db, scope, style)? >= cap(style) {
                return Ok(error("lexicon_full"));
            }
            save(db, style, &mut entry)?;
            Ok(if style {
                json!({"ok":true,"item":entry,"stats":style_list(db,key,"",&cfg)?["stats"]})
            } else {
                json!({"ok":true,"entry":entry})
            })
        }
        ("POST", "/api/group-styles/review" | "/api/slang/review") => review(
            db,
            scope,
            style,
            text(&args["id"]),
            text(&args["action"]),
            args,
            stamp,
        ),
        (
            "POST",
            "/api/slang/clear"
            | "/api/slang/batch-delete"
            | "/api/slang/batch-confirm"
            | "/api/slang/batch-reject",
        ) => batch(db, scope, path, args, stamp),
        ("POST", "/api/slang/research") => Ok(error("external_research_disabled")),
        _ => {
            let Some(tail) = path.strip_prefix("/api/slang/") else {
                return Ok(error("unknown_lexicon_route"));
            };
            let (id, action) = match (method, tail.split_once('/')) {
                ("PATCH", None) => (tail, "edit"),
                ("DELETE", None) => (tail, "delete"),
                ("POST", Some((id, action @ ("confirm" | "reject")))) => (id, action),
                _ => return Ok(error("unknown_lexicon_route")),
            };
            review(db, scope, false, id, action, args, stamp)
        }
    }
}
