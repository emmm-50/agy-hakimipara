//! Compatibility for the original console's unscoped maintenance buttons.
//! A request never supplies its own grants. Resolve individual scopes via
//! the host ACL, and only then inspect or change their data.
use super::{Host, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
const FAILED: &str = "history_failed";
pub(super) fn handles(path: &str) -> bool {
    matches!(
        path,
        "/api/memory-v2/flush"
            | "/api/memory-v2/sleep"
            | "/api/memory-v2/member-consolidate"
            | "/api/memory-v2/conflicts"
            | "/api/memory-v2/conflict-resolve"
            | "/api/memory-v2/relation"
            | "/api/memory-v2/relation-delete"
            | "/api/semantic-aux"
            | "/api/semantic-aux/sync-embeddings"
    )
}
impl Host {
    pub(super) fn care(
        &self,
        db: &Connection,
        cmd: &Value,
        input: &Value,
        method: &str,
        path: &str,
        args: &Value,
    ) -> Result<Value> {
        let apply = |v: &Value, args: &Value| {
            crate::memory_care::handle(db, v, path, method, args).map_err(|_| FAILED)
        };
        if input["key"] != "" {
            return apply(input, args);
        }
        let keys = self.overview_keys(cmd);
        if matches!(
            path,
            "/api/memory-v2/conflict-resolve" | "/api/memory-v2/relation-delete"
        ) {
            let table = if path.ends_with("relation-delete") {
                "session_relations_v1"
            } else {
                "session_conflicts_v1"
            };
            if !db.table_exists(None, table).map_err(|_| FAILED)? {
                return Err("scope_denied");
            }
            let key: String = db
                .query_row(
                    &format!("SELECT scope FROM {table} WHERE id=?"),
                    [args["id"].as_i64().ok_or("invalid_id")?],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|_| FAILED)?
                .filter(|k| keys.contains(k))
                .ok_or("scope_denied")?;
            return apply(&self.console_input(&key, &cmd["request"])?, args);
        }
        if path.ends_with("relation") || path.ends_with("member-consolidate") {
            return Err("missing_scope");
        }
        let tx = db.unchecked_transaction().map_err(|_| FAILED)?;
        let mut total = json!({"ok":true,"scopes":0});
        let mut conflicts = vec![];
        let mut remaining = crate::facts::bounded(&args["limit"], 60, 1, 200);
        for key in keys {
            let scoped = self.console_input(&key, &cmd["request"])?;
            let mut opts = args.clone();
            if path.ends_with("sync-embeddings") {
                if remaining == 0 {
                    break;
                }
                opts["limit"] = remaining.into()
            }
            let v = apply(&scoped, &opts)?;
            if v["ok"] != true {
                return Ok(v);
            }
            total["scopes"] = (total["scopes"].as_u64().unwrap() + 1).into();
            if let Some(rows) = v["conflicts"].as_array() {
                conflicts.extend_from_slice(rows)
            }
            if let Some(cfg) = v.get("config") {
                total["config"] = cfg.clone()
            }
            for k in [
                "embedded",
                "processed",
                "failed",
                "newConflicts",
                "deepConsolidated",
            ] {
                if let Some(n) = v[k].as_i64() {
                    total[k] = (total[k].as_i64().unwrap_or(0) + n).into()
                }
            }
            remaining = remaining
                .saturating_sub(v["processed"].as_i64().unwrap_or(0))
                .max(0);
            for k in ["embeddingStats", "result", "sleep"] {
                for (field, val) in v[k].as_object().into_iter().flatten() {
                    if let Some(n) = val.as_i64().filter(|_| field != "ranAt") {
                        total[k][field] = (total[k][field].as_i64().unwrap_or(0) + n).into()
                    } else if !val.is_array() || val.as_array().is_some_and(|a| !a.is_empty()) {
                        total[k][field] = val.clone()
                    }
                }
            }
        }
        if total["scopes"] == 0 {
            return Err("missing_scope");
        }
        if path.ends_with("conflicts") {
            conflicts.sort_by_key(|r| std::cmp::Reverse(r["createdAt"].as_i64()));
            conflicts.truncate(200);
            total["conflicts"] = conflicts.into()
        }
        tx.commit().map_err(|_| FAILED)?;
        Ok(total)
    }
    pub(super) fn slang_tool(
        &mut self,
        key: &str,
        req: &Value,
        db: Option<&Connection>,
    ) -> Result<Value> {
        let name = req["tool"]["name"].as_str().ok_or("invalid_tool_request")?;
        let submit = name == "qq_slang_submit";
        let (flag, path, method, fields) = if submit {
            (
                "canSubmitSlang",
                "/api/socialV2/slang/submit",
                "POST",
                &["content", "context"][..],
            )
        } else {
            (
                "canReadSlang",
                "/api/socialV2/slang/query",
                "GET",
                &["q"][..],
            )
        };
        let id = req["turnId"].as_str().ok_or("invalid_turn")?;
        if self.service_grant(id, flag, self.now) != Some(key) {
            return Err("tool_denied");
        }
        let args = &req["tool"]["arguments"];
        if args.as_object().is_none_or(|o| {
            o.iter().any(|(k, v)| {
                if k == "key" {
                    v != key
                } else {
                    !fields.contains(&k.as_str()) || !v.is_string()
                }
            })
        }) {
            return Err("invalid_tool_arguments");
        }
        let mut input = self.request(key, "toolCall");
        if !crate::session_policy::apply(&mut input, &mut None) {
            return Err("tool_denied");
        }
        let result = crate::lexicon::handle(
            self.sessions
                .persistent_db()
                .or(db)
                .ok_or("history_disabled")?,
            &input,
            path,
            method,
            args,
        )
        .map_err(|_| FAILED)?;
        self.record_service(key, name, self.now, result["ok"] == true);
        Ok(result)
    }
}
