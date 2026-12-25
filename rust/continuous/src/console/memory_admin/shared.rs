use super::*;
use crate::content_guard::sensitive;
use crate::facts::text;

const FLAGS: [&str; 4] = [
    "enabled",
    "injectOwnerPrivate",
    "injectGroupPublic",
    "allowCatWritePublic",
];

fn configure(db: &Connection, input: &Value) -> Result<Value> {
    let patch = &input["config"];
    let Some(fields) = patch.as_object().filter(|m| !m.is_empty()) else {
        return Ok(fail("invalid_config"));
    };
    let policy = &input["policy"]["sharedMemory"];
    let old: Option<String> = db
        .query_row(
            "SELECT settings FROM shared_config_v1 WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut saved = old
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| json!({}));
    for (k, v) in fields {
        if FLAGS.contains(&k.as_str()) && v.is_boolean() {
            if v == true && policy[k] == false {
                return Ok(fail("policy_denied"));
            }
            saved[k] = v.clone();
        } else if matches!(k.as_str(), "promptInjectMax" | "maxEntries") && v.is_number() {
            saved[k] = v.clone();
        } else {
            return Ok(fail("invalid_config"));
        }
    }
    db.execute("INSERT INTO shared_config_v1 VALUES(1,?) ON CONFLICT(id) DO UPDATE SET settings=excluded.settings",[saved.to_string()])?;
    Ok(json!({"ok":true,"config":ledger::config(db,policy)?}))
}

fn update(db: &Connection, input: &Value) -> Result<Value> {
    let id = text(&input["id"]);
    let Some(mut row) = ledger::visible(db, true)?
        .into_iter()
        .find(|r| r["id"] == id)
    else {
        return Ok(fail("not_found"));
    };
    if input["op"] == "adminSharedDelete" {
        db.execute("DELETE FROM shared_entry_v1 WHERE id=?", [id])?;
        return Ok(json!({"ok":true,"removed":row}));
    }
    let previously_public = row["visibility"] == "public";
    for k in ["category", "visibility", "pinned"] {
        if let Some(v) = input.get(k) {
            row[k] = v.clone();
        }
    }
    if let Some(v) = input.get("content") {
        let content = ledger::clean(text(v), false);
        if content.is_empty() {
            return Ok(fail("empty_content"));
        }
        row["content"] = content.into();
    }
    let content = text(&row["content"]);
    if row["visibility"] == "public" {
        if (!previously_public || input.get("content").is_some())
            && input["sharedPublicApproved"] != true
        {
            return Ok(fail("public_review_required"));
        }
        if sensitive(content) || sensitive(text(&input["content"])) {
            return Ok(fail("content_blocked"));
        }
    }
    let folded = content.to_lowercase();
    let conflict: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM shared_entry_v1 WHERE visibility=? AND folded=? AND id<>?)",
        params![text(&row["visibility"]), folded, id],
        |r| r.get(0),
    )?;
    if conflict {
        return Ok(fail("duplicate_entry"));
    }
    db.execute("UPDATE shared_entry_v1 SET visibility=?,category=?,content=?,folded=?,pinned=?,updated=? WHERE id=?",
        params![text(&row["visibility"]),text(&row["category"]),content,folded,row["pinned"]==true,input["now"].as_i64(),id])?;
    row["updatedAt"] = input["now"].clone();
    Ok(json!({"ok":true,"entry":row}))
}

pub(super) fn run(db: &Connection, input: &Value) -> Result<Value> {
    ledger::init(db)?;
    let op = text(&input["op"]);
    let filter = matches!(op, "adminSharedList" | "adminSharedClear");
    if input
        .get("visibility")
        .is_some_and(|v| !(matches!(v.as_str(), Some("public" | "owner")) || filter && v == "all"))
        || input.get("category").is_some_and(|v| {
            !(matches!(
                v.as_str(),
                Some("preference" | "event" | "note" | "group_fun")
            ) || filter && v == "all")
        })
        || input.get("pinned").is_some_and(|v| !v.is_boolean())
    {
        return Ok(fail("invalid_filter"));
    }
    match op {
        "adminSharedList" => {
            let mut request = input.clone();
            if request.get("limit").is_none() {
                request["limit"] = 100.into();
            }
            let mut out = ledger::query(&request, db, true)?;
            out["config"] = ledger::config(db, &input["policy"]["sharedMemory"])?;
            Ok(out)
        }
        "adminSharedConfig" => configure(db, input),
        "adminSharedUpsert" => {
            let raw = text(&input["content"]);
            if input["visibility"] == "public"
                && (sensitive(raw) || sensitive(&ledger::clean(raw, false)))
            {
                let mut private = input.clone();
                private["visibility"] = "owner".into();
                let mut out = ledger::admin_upsert(&private, db)?;
                if out["ok"] == true {
                    out["downgradedToOwner"] = true.into();
                }
                return Ok(out);
            }
            ledger::admin_upsert(input, db)
        }
        "adminSharedUpdate" | "adminSharedDelete" => update(db, input),
        "adminSharedClear" => {
            // The console always sends both filters, including explicit "all".
            if input.get("visibility").is_none() || input.get("category").is_none() {
                return Ok(fail("missing_filter"));
            }
            let count=db.execute("DELETE FROM shared_entry_v1 WHERE (?1='all' OR visibility=?1) AND (?2='all' OR category=?2)",
                params![text(&input["visibility"]),text(&input["category"])])?;
            Ok(json!({"ok":true,"removedCount":count}))
        }
        _ => Ok(fail("invalid_operation")),
    }
}
