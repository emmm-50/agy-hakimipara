//! Per-field overrides on the session owner's locked connection. NULL is
//! an explicit deletion, not an invitation to reapply a startup default.
use super::{content, name, prompt, Result, Settings, HINTS};
use crate::{content_guard::sensitive, session_policy, sessions::canonical};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

const FAILED: &str = "settings_store_failed";
const DENIED: &str = "settings_store_denied";
fn db<T>(value: rusqlite::Result<T>) -> Result<T> {
    value.map_err(|_| FAILED)
}
fn authorized(config: &Value, permission: &str) -> bool {
    config["permissions"][permission] == true && config["policy"][permission] != false
}
fn scope_allowed(config: &Value, key: &str, flag: &str) -> bool {
    if canonical(key).as_deref() != Some(key) {
        return false;
    }
    let mut request = json!({"key":key,"op":"console","policy":config["policy"],"canSetWakeConfig":config["permissions"]["canSetWakeConfig"]});
    if config["policy"]["separateToolFlags"] == true {
        request["policy"]["tools"]["setWakeConfig"] = true.into();
    }
    session_policy::apply(&mut request, &mut None)
        && (flag != "canSetWakeConfig" || request[flag] == true)
}

impl Settings {
    pub(crate) fn open(config: &Value, owner: Option<&Connection>) -> Result<Self> {
        let mut settings = Self::new(config)?;
        if config["persistConsoleSettings"] != true {
            return Ok(settings);
        }
        if !authorized(config, "canUseConsole") || !authorized(config, "canPersistConsoleSettings")
        {
            return Err(DENIED);
        }
        let tx = db(owner
            .ok_or("persistent_sessions_required")?
            .unchecked_transaction())?;
        db(tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS console_overrides_v1(
            kind TEXT NOT NULL, target TEXT NOT NULL, value TEXT, created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL, PRIMARY KEY(kind,target)) WITHOUT ROWID;",
        ))?;
        settings
            .overrides
            .retain(|k, _| scope_allowed(config, k, "canManageRoles"));
        settings
            .prompts
            .retain(|k, _| scope_allowed(config, k, "canManageInitialPrompts"));
        settings
            .hints
            .retain(|k, _| scope_allowed(config, k, "canSetWakeConfig"));
        settings.restore(config, &tx)?;
        db(tx.commit())?;
        settings.persist = true;
        Ok(settings)
    }

    fn restore(&mut self, config: &Value, conn: &Connection) -> Result<()> {
        // Filter metadata before fetching any stored operator text.
        let manage_wake = config["policy"]["separateToolFlags"] == true
            || (config["policy"]["tools"]["setWakeConfig"] != false
                && config["policy"]["socialV2"]["tools"]["setWakeConfig"] != false);
        let mut stmt =
            db(conn.prepare("SELECT kind,target FROM console_overrides_v1 ORDER BY kind,target"))?;
        let mut rows = db(stmt.query([]))?;
        let mut get=db(conn.prepare("SELECT value,created_ms,updated_ms FROM console_overrides_v1 WHERE kind=? AND target=?"))?;
        while let Some(row) = db(rows.next())? {
            let kind: String = db(row.get(0))?;
            let key: String = db(row.get(1))?;
            let flag = match kind.as_str() {
                "card" | "role" | "history" | "mode" => "canManageRoles",
                "affection" if key.is_empty() => "canWriteProfiles",
                "wake" | "preset" => "canSetWakeConfig",
                "prompt" => "canManageInitialPrompts",
                k if HINTS.contains(&k) => "canSetWakeConfig",
                _ => return Err(FAILED),
            };
            let global = matches!(kind.as_str(), "card" | "history")
                || (matches!(
                    kind.as_str(),
                    "role" | "mode" | "wake" | "preset" | "affection"
                ) && key.is_empty());
            if !authorized(config, flag) || (!global && !scope_allowed(config, &key, flag)) {
                continue;
            }
            let (text, created, updated): (Option<String>, i64, i64) = db(get
                .query_row(params![kind, key], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                }))?;
            if text.as_deref().is_some_and(sensitive) {
                return Err(FAILED);
            }
            match kind.as_str() {
                "affection" => {
                    let saved: Value =
                        serde_json::from_str(text.as_deref().ok_or(FAILED)?).map_err(|_| FAILED)?;
                    self.update_affection(&saved, true).map_err(|_| FAILED)?;
                }
                "history" => self.load_history(&key, text.as_deref().ok_or(FAILED)?)?,
                "mode" => {
                    self.silent = match text.as_deref() {
                        Some("silent") => true,
                        Some("active") => false,
                        _ => return Err(FAILED),
                    }
                }
                "preset" => {
                    self.preset = Value::Null;
                    if let Some(raw) = text.filter(|_| manage_wake) {
                        let saved: Value = serde_json::from_str(&raw).map_err(|_| FAILED)?;
                        let mut patch = saved["socialV2"].clone();
                        if !patch.is_object() {
                            return Err(FAILED);
                        }
                        // Legacy partial writes could materialize an absent
                        // tool map as null. This is never a grant.
                        if patch["tools"].is_null() {
                            patch["tools"] = self.base["tools"].clone();
                        }
                        patch["maxConcurrentTurns"] = saved["maxConcurrentTurns"].clone();
                        let mut clean = super::social::validated(&self.base, &json!({}), &patch)?;
                        let max = clean.as_object_mut().unwrap().remove("maxConcurrentTurns");
                        self.preset = json!({"savedAt":saved["savedAt"].as_i64().ok_or(FAILED)?,"maxConcurrentTurns":max,"socialV2":clean});
                    }
                }
                "wake" => {
                    if manage_wake {
                        let mut body: Value = serde_json::from_str(text.as_deref().ok_or(FAILED)?)
                            .map_err(|_| FAILED)?;
                        if body.get("tools").is_some_and(Value::is_null) {
                            body.as_object_mut().unwrap().remove("tools");
                        }
                        self.update_global(&body)?;
                    }
                }
                "card" => {
                    name(&json!(key))?;
                    if sensitive(&key) {
                        return Err(FAILED);
                    }
                    if let Some(s) = text {
                        self.roles.insert(key, content(&json!(s))?);
                    } else {
                        self.roles.remove(&key);
                    }
                }
                "role" => {
                    if let Some(s) = text.as_ref() {
                        name(&json!(s))?;
                    }
                    if key.is_empty() {
                        self.current = text;
                    } else if let Some(s) = text {
                        self.overrides.insert(key, s);
                    } else {
                        self.overrides.remove(&key);
                    }
                }
                "prompt" => {
                    if let Some(s) = text {
                        let value = prompt(&json!(s), self.max_prompt)?;
                        self.prompts.insert(key, (value, created, updated));
                    } else {
                        self.prompts.remove(&key);
                    }
                }
                _ => {
                    let entry = self.hints.entry(key.clone()).or_insert_with(|| json!({}));
                    match text.as_deref() {
                        Some("1") => entry[&kind] = true.into(),
                        Some("0") => entry[&kind] = false.into(),
                        None => {
                            entry.as_object_mut().ok_or(FAILED)?.remove(&kind);
                        }
                        _ => return Err(FAILED),
                    }
                    if entry.as_object().is_some_and(|e| e.is_empty()) {
                        self.hints.remove(&key);
                    }
                }
            }
        }
        self.overrides
            .retain(|_, role| self.roles.contains_key(role));
        if self
            .current
            .as_ref()
            .is_some_and(|r| !self.roles.contains_key(r))
        {
            self.current = None;
        }
        Ok(())
    }

    pub(crate) fn dispatch_request(
        &mut self,
        input: &Value,
        owner: Option<&Connection>,
    ) -> Option<Value> {
        if !Self::handles(input["request"]["path"].as_str()?) {
            return None;
        }
        let result = if self.persist && input["request"]["method"] == "POST" {
            // Make the memory swap the last, infallible step after COMMIT.
            let mut candidate = self.clone();
            candidate.dispatch(input).and_then(|reply| {
                candidate.save(self, input, owner)?;
                *self = candidate;
                Ok(reply)
            })
        } else {
            self.dispatch(input)
        };
        Some(result.unwrap_or_else(|error| json!({"ok":false,"error":error})))
    }

    fn save(&self, previous: &Self, input: &Value, owner: Option<&Connection>) -> Result<()> {
        if input["canPersistConsoleSettings"] != true
            || input["policy"]["canPersistConsoleSettings"] == false
        {
            return Err(DENIED);
        }
        let (_, path, body) = super::super::params(input)?;
        let key = input["key"].as_str().ok_or(DENIED)?;
        let tx = db(owner
            .ok_or("persistent_sessions_required")?
            .unchecked_transaction())?;
        let write = |kind: &str,
                     target: &str,
                     value: Option<&str>,
                     created: i64,
                     updated: i64|
         -> Result<()> {
            if (kind == "card" && sensitive(target)) || value.is_some_and(sensitive) {
                return Err("unsafe_settings_text");
            }
            db(tx.execute(
                "INSERT INTO console_overrides_v1(kind,target,value,created_ms,updated_ms)
                VALUES(?,?,?,?,?) ON CONFLICT(kind,target) DO UPDATE SET value=excluded.value,
                created_ms=excluded.created_ms,updated_ms=excluded.updated_ms",
                params![kind, target, value, created, updated],
            ))?;
            Ok(())
        };
        let card = |role: &str| write("card", role, self.roles.get(role).map(String::as_str), 0, 0);
        let selection = |scope: &str, role: Option<&str>| write("role", scope, role, 0, 0);
        match path {
            "/api/role-mode" => write(
                "mode",
                "",
                Some(if self.silent { "silent" } else { "active" }),
                0,
                0,
            )?,
            "/api/socialV2/custom-preset" => {
                let saved = self.preset.is_object().then(|| self.preset.to_string());
                write("preset", "", saved.as_deref(), 0, 0)?;
                if body["action"] == "apply" {
                    write("wake", "", Some(&self.global.to_string()), 0, 0)?;
                }
            }
            "/api/memory-v2/affection/config" => {
                write("affection", "", Some(&self.affection.to_string()), 0, 0)?
            }
            "/api/socialV2/config" => write("wake", "", Some(&self.global.to_string()), 0, 0)?,
            "/api/socialV2/initial-prompt" => {
                if let Some((s, c, u)) = self.prompts.get(key) {
                    write("prompt", key, Some(s), *c, *u)?;
                } else {
                    write("prompt", key, None, 0, 0)?;
                }
            }
            "/api/socialV2/session-hints" => {
                for field in HINTS {
                    if body.get(field).is_some() {
                        write(
                            field,
                            key,
                            body[field].as_bool().map(|b| if b { "1" } else { "0" }),
                            0,
                            0,
                        )?;
                    }
                }
            }
            "/api/role" | "/api/roles/session" => {
                let (scope, role) = if path == "/api/role" {
                    ("", self.current.as_deref())
                } else {
                    (key, self.overrides.get(key).map(String::as_str))
                };
                // Persist only the selected card, not the seed catalog.
                if let Some(r) = role {
                    card(r)?;
                }
                selection(scope, role)?;
            }
            "/api/roles/create" | "/api/roles/update" | "/api/roles/rollback" => {
                card(name(&body["name"])?)?
            }
            "/api/roles/rename" | "/api/roles/delete" => {
                let rename = path == "/api/roles/rename";
                let from = name(&body[if rename { "from" } else { "name" }])?;
                if rename {
                    card(name(&body["to"])?)?;
                }
                card(from)?;
                if self.current != previous.current {
                    selection("", self.current.as_deref())?;
                }
                for (scope, old) in &previous.overrides {
                    if old == from {
                        selection(scope, self.overrides.get(scope).map(String::as_str))?;
                    }
                }
                // A role still bound outside current authorization cannot
                // be removed or renamed by silently rewriting other scopes.
                if !self.roles.contains_key(from) && db(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM console_overrides_v1 WHERE kind='role' AND value=?)",
                    [from],|r|r.get::<_,bool>(0)))?{return Err("role_in_use");}
            }
            "/api/roles/limit" => {} // Runtime tuning is not persisted.
            _ => return Err(DENIED),
        }
        if matches!(
            path,
            "/api/roles/rollback" | "/api/roles/delete" | "/api/roles/update"
        ) {
            let role = name(&body["name"])?;
            write(
                "history",
                role,
                Some(&self.history(role, true).to_string()),
                0,
                0,
            )?;
        }
        db(tx.commit())
    }
}
