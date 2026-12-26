//! Trusted local control requests. No HTTP server or implicit default scope.
use super::{Host, Result};
use crate::{console, sessions::canonical};
use rusqlite::Connection;
use serde_json::{json, Value};

impl Host {
    fn status_scopes(&self, cmd: &Value, status: &mut Value) {
        let keys = self.overview_keys(cmd);
        for (kind, field) in [("private:", "allowPrivate"), ("group:", "allowGroups")] {
            status[field] = json!(keys
                .iter()
                .filter_map(|k| k.strip_prefix(kind))
                .collect::<Vec<_>>());
        }
        let owner = &self.config["policy"]["ownerQQ"];
        if keys.contains(&format!("private:{}", crate::js::js_to_string(owner))) {
            status["ownerQQ"] = owner.clone();
        }
        status["socialV2Paused"] = (self.access.paused
            || self.config["policy"]["paused"] == true
            || self.config["policy"]["socialV2"]["paused"] == true)
            .into();
    }
    pub(super) fn console_input(&self, key: &str, req: &Value) -> Result<Value> {
        let mut input = self.request(key, "console");
        if key.is_empty() {
            for (flag, name) in [
                ("canReadUsage", "usage"),
                ("canReadProfiles", "memory"),
                ("canWriteProfiles", "memory"),
                ("canReadStatus", "socialState"),
                ("canReadToolLog", "toolLog"),
            ] {
                if input["policy"][flag] == false
                    || input["policy"]["tools"][name] == false
                    || input["policy"]["socialV2"]["tools"][name] == false
                {
                    input[flag] = false.into();
                }
            }
        }
        if input["canUseConsole"] != true || input["policy"]["canUseConsole"] == false {
            return Err("console_denied");
        }
        if !key.is_empty() && !crate::session_policy::apply(&mut input, &mut None) {
            return Err("console_denied");
        }
        if key.is_empty() && req["path"] == "/api/socialV2/initial-prompt" {
            input["authorizedPromptKeys"] = json!(self
                .settings
                .scoped_keys()
                .filter(|k| self.allowed(k))
                .collect::<Vec<_>>());
        }
        input["request"] = req.clone();
        Ok(input)
    }
    pub(super) fn console(
        &mut self,
        cmd: Value,
        db: Option<&Connection>,
        out: &mut super::Output,
    ) -> Result<String> {
        if console::update_disabled(&cmd) {
            return Ok(
                json!({"ok":false,"status":403,"error":"online_updates_disabled"}).to_string(),
            );
        }
        let req = &cmd["request"];
        let mut key = String::new();
        for group in [&cmd, &req["query"], &req["body"]] {
            for name in ["key", "scope", "sessionKey", "groupId"] {
                let Some(v) = group.get(name).filter(|v| !v.is_null() && **v != "") else {
                    continue;
                };
                let candidate = if name == "groupId" && v == "private" {
                    format!("private:{}", crate::js::js_to_string(&group["userId"]))
                } else if name == "groupId" {
                    format!("group:{}", crate::js::js_to_string(v))
                } else {
                    v.as_str().ok_or("invalid_key")?.into()
                };
                let k = canonical(&candidate).ok_or("invalid_key")?;
                if !key.is_empty() && key != k {
                    return Err("scope_mismatch");
                }
                key = k;
            }
        }
        if key.is_empty()
            && req["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/api/shared-memory/admin/"))
        {
            key = canonical(&format!(
                "private:{}",
                crate::js::js_to_string(&self.config["policy"]["ownerQQ"])
            ))
            .ok_or("console_denied")?;
        }
        let mut input = self.console_input(&key, req)?;
        input["sharedPublicApproved"] = (self.config["sharedPublicApproved"] == true).into();
        if req["path"] == "/api/memory-v2/preview" {
            let id = crate::js::js_to_string(&req["query"]["speakerId"]);
            if let Some(k) = canonical(&format!("private:{id}")) {
                if self.allowed(&k)
                    && self.sessions.flight(&k).is_none()
                    && self.console_input(&k, req)?["canRecallFacts"] == true
                {
                    input["previewPrivateKey"] = k.into();
                }
            }
        }
        let (method, path, args) = console::params(&input)?;
        if super::care::handles(path) {
            let store = self
                .sessions
                .persistent_db()
                .or(db)
                .ok_or("history_disabled")?;
            return Ok(self
                .care(store, &cmd, &input, method, path, args)?
                .to_string());
        }
        if path == "/api/slang"
            || path.starts_with("/api/slang/")
            || path == "/api/group-styles"
            || path.starts_with("/api/group-styles/")
        {
            let store = self
                .sessions
                .persistent_db()
                .or(db)
                .ok_or("history_disabled")?;
            let mut result = crate::lexicon::handle(store, &input, path, method, args)
                .map_err(|_| "lexicon_store_failed")?;
            if key.is_empty() && path == "/api/group-styles" && result["ok"] == true {
                result["groups"] = self
                    .overview_keys(&cmd)
                    .iter()
                    .filter_map(|k| {
                        k.strip_prefix("group:")
                            .map(|id| json!({"key":k,"id":id,"label":k,"displayName":id}))
                    })
                    .collect();
            }
            return Ok(result.to_string());
        }
        let read = method == "GET";
        let post = method == "POST";
        let path = path.to_owned();
        if matches!(
            path.as_str(),
            "/api/engine/model"
                | "/api/dsh/model"
                | "/api/engine/effort"
                | "/api/dsh/effort"
                | "/api/session/model"
        ) {
            if !(read || post) || path == "/api/session/model" && key.is_empty() {
                return Err("invalid_model_request");
            }
            return Ok(self.model_settings(&input, post)?.to_string());
        }
        if matches!(
            path.as_str(),
            "/api/whitelist" | "/api/permissions" | "/api/socialV2/activity" | "/api/silence-judge"
        ) {
            if !read && !post {
                return Err("invalid_console_request");
            }
            return Ok(self.access(&path, post, &input)?.to_string());
        }
        let overview = path == "/api/memory-v2/overview" && key.is_empty() && read;
        let store = self.sessions.persistent_db().or(db);
        if path == "/api/reminders" || path.starts_with("/api/reminders/") {
            if input["canManageReminders"] != true || input["policy"]["canManageReminders"] == false
            {
                return Err("console_denied");
            }
            let db = store.ok_or("history_disabled")?;
            if key.is_empty() {
                input["authorizedReminderKeys"] = json!(crate::reminders::scopes(db)
                    .map_err(|_| "history_failed")?
                    .into_iter()
                    .filter(|k| self.allowed(k))
                    .collect::<Vec<_>>());
            }
            let v = crate::reminders::run(&input, db).map_err(|_| "history_failed")?;
            if v["ok"] == true && path == "/api/reminders/trigger" {
                return Ok(self
                    .queue_instruction(
                        v["key"].as_str().ok_or("invalid_scope")?,
                        "reminder",
                        v["text"].as_str().ok_or("invalid_reminder")?,
                    )?
                    .to_string());
            }
            return Ok(v.to_string());
        }
        let affection = path == "/api/memory-v2/affection" && read && key.is_empty();
        let recalls = path == "/api/memory-v2/recalls" && read && key.is_empty();
        let mut keys = if affection {
            console::project(&input)?;
            self.overview_keys(&cmd)
        } else if recalls {
            console::project(&input)?;
            console::memory_admin::recall_scopes(store.ok_or("history_disabled")?)
                .map_err(|_| "history_failed")?
                .into_iter()
                .filter(|k| self.allowed(k))
                .collect()
        } else if overview {
            console::project(&input)?;
            self.sessions
                .memory_groups(db)
                .map_err(|_| "history_failed")?
                .into_iter()
                .filter(|k| self.allowed(k))
                .collect()
        } else if key.is_empty() {
            let mut seen = std::collections::HashSet::new();
            self.keys
                .iter()
                .chain(&self.persisted)
                .chain(
                    self.settings
                        .scoped_keys()
                        .filter(|_| matches!(path.as_str(), "/api/roles" | "/api/socialV2/config")),
                )
                .filter(|k| seen.insert((*k).clone()) && self.allowed(k))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![key.clone()]
        };
        if key.is_empty() && path.starts_with("/api/tokens/") && input["canReadUsage"] == true {
            if let Some(db) = store {
                if db
                    .table_exists(None, "usage_turn_v1")
                    .map_err(|_| "history_failed")?
                {
                    let mut stmt = db
                        .prepare("SELECT DISTINCT scope FROM usage_turn_v1")
                        .map_err(|_| "history_failed")?;
                    for row in stmt
                        .query_map([], |r| r.get::<_, String>(0))
                        .map_err(|_| "history_failed")?
                    {
                        let scope = row.map_err(|_| "history_failed")?;
                        if !keys.contains(&scope) && self.allowed(&scope) {
                            keys.push(scope);
                        }
                    }
                }
            }
        }
        if path == "/api/tokens/reset" {
            return Ok(self.activity.reset(&input, &keys, store).to_string());
        }
        input["activeKeys"] = json!(keys
            .iter()
            .filter(|k| self.sessions.flight(k).is_some())
            .collect::<Vec<_>>());
        if path == "/api/session/reset" && self.commands.busy(&key) {
            return Err("session_busy");
        }
        if path == "/api/socialV2/reset" {
            if keys.iter().any(|k| self.commands.busy(k)) {
                return Err("session_busy");
            }
            if !post
                || input["canResetSession"] != true
                || input["policy"]["canResetSession"] == false
                || (!key.is_empty() && req["body"]["all"] == true)
            {
                return Err("console_denied");
            }
            if keys.iter().any(|k| {
                self.sessions
                    .flight(k)
                    .is_some_and(|f| f.awaiting_confirmation())
            }) {
                return Err("session_busy");
            }
            let cancelled: Vec<_> = keys
                .iter()
                .filter_map(|k| {
                    self.sessions
                        .flight(k)
                        .map(|f| json!({"type":"cancelled","key":k,"turnId":f.id()}))
                })
                .collect();
            self.sessions
                .reset_scopes(&keys)
                .map_err(|_| "history_failed")?;
            out.retired.extend(keys.iter().cloned());
            for event in cancelled {
                out.effect(
                    event,
                    &crate::sessions::Reply::new(Value::Null, vec![]).unwrap(),
                );
            }
            self.keys.retain(|k| !keys.contains(k));
            self.persisted.retain(|k| !keys.contains(k));
            for key in &keys {
                self.due.remove(key);
                self.instructions.remove(key);
                self.prepared.remove(key);
            }
            return Ok(json!({"ok":true,"resetCount":keys.len()}).to_string());
        }
        if matches!(
            path.as_str(),
            "/api/socialV2/feedback" | "/api/socialV2/feedback-clear"
        ) {
            return Ok(self.feedback(&input, false)?.to_string());
        }
        if path == "/api/context-guard" {
            if post && input["policy"]["canManageContextGuard"] == false {
                return Err("console_denied");
            }
            let result = console::guard(&input)?;
            if post {
                if self.config["persistConsoleSettings"] == true {
                    self.sessions
                        .persistent_db()
                        .ok_or("persistent_sessions_required")?
                        .execute(
                            "INSERT OR REPLACE INTO console_guard_v1 VALUES(1,?)",
                            [result["contextGuard"].to_string()],
                        )
                        .map_err(|_| "settings_store_failed")?;
                }
                self.config["contextGuard"] = result["contextGuard"].clone();
            }
            return Ok(result.to_string());
        }
        if path == "/api/live/inject" && post {
            return Ok(self
                .queue_instruction(
                    &key,
                    "inject",
                    req["body"]["text"].as_str().ok_or("invalid_instruction")?,
                )?
                .to_string());
        }
        if path == "/api/live/abort" && !read {
            if !post || key.is_empty() || input["canAbortTurn"] != true {
                return Err("console_denied");
            }
            let dropped = self.instructions.remove(&key).is_some();
            let Some(f) = self.sessions.flight(&key) else {
                return Ok(json!({"ok":true,"key":key,"stopped":dropped}).to_string());
            };
            if f.awaiting_confirmation() {
                return Err("session_busy");
            }
            let id = f.id().to_owned();
            let mut cancel = self.request(&key, "cancel");
            cancel["turnId"] = f.id().into();
            let reply = self.call(cancel, db)?;
            if self.sessions.flight(&key).is_some() {
                return Err("abort_failed");
            }
            self.due.remove(&key);
            self.prepared.remove(&key);
            out.effect(json!({"type":"cancelled","key":key,"turnId":id}), &reply);
            return Ok(json!({"ok":true,"key":key,"stopped":true}).to_string());
        }
        let active_keys: Vec<_> = keys
            .iter()
            .filter(|k| self.keys.contains(*k) || self.persisted.contains(*k))
            .cloned()
            .collect();
        // Subscription is authorized by the current policy even before the
        // first message. The status response still contains no imaginary row.
        if path == "/api/live/status" && !key.is_empty() && active_keys.is_empty() {
            input["key"] = "".into();
            if let Some(query) = input["request"]["query"].as_object_mut() {
                for field in ["key", "scope", "sessionKey"] {
                    query.remove(field);
                }
            }
        }
        if let Some(v) = self.activity.read(&input, &active_keys) {
            return Ok(v.to_string());
        }
        let aggregate = read
            && key.is_empty()
            && matches!(
                path.as_str(),
                "/api/memory-v2/recalls"
                    | "/api/memory-v2/affection"
                    | "/api/memory-v2/overview"
                    | "/api/sessions"
                    | "/api/socialV2/states"
                    | "/api/roles"
                    | "/api/socialV2/config"
                    | "/api/tokens/summary"
                    | "/api/tokens/series"
                    | "/api/tokens/recent"
            );
        if !aggregate {
            if let Some(mut out) = self
                .settings
                .dispatch_request(&input, self.sessions.persistent_db())
            {
                if post && out["ok"] == true {
                    self.due.clear();
                    if path == "/api/socialV2/config"
                        || path == "/api/socialV2/custom-preset" && out["action"] == "apply"
                    {
                        self.limit = self.settings.limit().unwrap_or(self.limit);
                        let force = self.settings.take_force_sync();
                        let fresh = self.request("", "console");
                        let n = self
                            .sessions
                            .sync_wake(&keys, &fresh["wake"], force, self.now)
                            .map_err(|_| "history_failed")?;
                        out["forceSyncedCount"] = if force { n } else { 0 }.into();
                        if !self.settings.enabled() {
                            self.sessions.clear_schedules(&keys);
                        }
                    }
                }
                return Ok(out.to_string());
            }
            if key.is_empty() {
                if !read
                    || !matches!(
                        path.as_str(),
                        "/api/status" | "/api/socialV2/activity" | "/api/socialV2/config"
                    )
                {
                    return Err("missing_scope");
                }
                let mut projected = console::project(&input)?;
                projected["st"] = json!({});
                let mut value = console::view(&mut projected).0;
                if path == "/api/status" && value["ok"] == true {
                    self.status_scopes(&cmd, &mut value);
                }
                let encoded = value.to_string();
                if path == "/api/status" {
                    out.console_status = Some(value);
                }
                return Ok(encoded);
            }
            let mut projected = console::project(&input)?;
            projected["consoleRead"] = read.into();
            if path == "/api/session/reset"
                && self
                    .sessions
                    .flight(&key)
                    .is_some_and(|f| f.awaiting_confirmation())
            {
                return Err("session_busy");
            }
            let prior = self.sessions.flight(&key).map(|f| f.id().to_owned());
            let mut reply = self.call(projected, db)?;
            if reply.value["reset"] == true && path == "/api/session/reset" {
                out.retired.push(key.clone());
                self.instructions.remove(&key);
                self.prepared.remove(&key);
                self.keys.retain(|k| k != &key);
                self.persisted.retain(|k| k != &key);
                self.due.remove(&key);
                if let Some(id) = prior {
                    out.effect(json!({"type":"cancelled","key":key,"turnId":id}), &reply);
                }
            } else if !read && reply.value["ok"] == true {
                self.due.remove(&key);
                if !self.keys.contains(&key) {
                    self.keys.push_back(key);
                }
            }
            console::finish(req, &mut reply.value);
            if path == "/api/status" {
                if reply.value["ok"] == true {
                    self.status_scopes(&cmd, &mut reply.value);
                }
                out.console_status = Some(reply.value.clone());
            }
            return crate::encode(&reply.value, reply.escapes).map_err(|_| "processing_failed");
        }
        if path != "/api/roles" {
            console::project(&input)?;
        }
        let mut rows = Vec::new();
        if keys.is_empty() && path.starts_with("/api/tokens/") {
            rows.push(crate::usage_records::empty(&console::project(&input)?));
        }
        if keys.is_empty() && path == "/api/socialV2/config" {
            if let Some(value) = self
                .settings
                .dispatch_request(&input, self.sessions.persistent_db())
            {
                rows.push(value)
            } else {
                let mut projected = console::project(&input)?;
                projected["st"] = json!({});
                rows.push(console::view(&mut projected).0);
            }
        }
        if path == "/api/roles" && keys.is_empty() {
            rows.push(
                self.settings
                    .dispatch_request(&input, self.sessions.persistent_db())
                    .ok_or("unsupported_console_route")?,
            );
        }
        for k in keys {
            let scoped = self.console_input(&k, req)?;
            let row = if let Some(v) = self
                .settings
                .dispatch_request(&scoped, self.sessions.persistent_db())
            {
                v
            } else {
                let mut projected = console::project(&scoped)?;
                projected["consoleRead"] = true.into();
                self.call(projected, db)?.value
            };
            rows.push(row);
        }
        let mut value = if affection {
            let mut counts = json!({"total":0,"locked":0});
            let mut profiles = Vec::new();
            let mut logs = Vec::new();
            for mut row in rows {
                if row["ok"] != true {
                    return Ok(row.to_string());
                }
                for (k, n) in row["stageCounts"].as_object().into_iter().flatten() {
                    counts[k] = (counts[k].as_u64().unwrap_or(0) + n.as_u64().unwrap_or(0)).into();
                }
                if let Some(list) = row["profiles"].as_array_mut() {
                    profiles.append(list)
                }
                if let Some(list) = row["recentLogs"].as_array_mut() {
                    logs.append(list)
                }
            }
            profiles.sort_by(|a, b| {
                b["affinity"]
                    .as_f64()
                    .partial_cmp(&a["affinity"].as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            logs.sort_by_key(|l| std::cmp::Reverse(l["createdAt"].as_i64().unwrap_or(0)));
            logs.truncate(40);
            let groups: Vec<_> = self
                .overview_keys(&cmd)
                .into_iter()
                .filter_map(|k| k.strip_prefix("group:").map(str::to_owned))
                .collect();
            json!({"ok":true,"profiles":profiles,"stageCounts":counts,"stages":crate::profiles::affection_stages(),"recentLogs":logs,"config":input["affectionConfig"],"groups":groups,"groupNames":{}})
        } else if recalls {
            console::memory_admin::aggregate_recalls(rows, req)
        } else if overview {
            merge_overview(rows, &input)
        } else {
            console::aggregate(&path, rows)
        };
        if path == "/api/sessions" {
            value["contextGuard"] = self.config["contextGuard"].clone();
        }
        console::finish(req, &mut value);
        Ok(value.to_string())
    }
}

fn merge_overview(rows: Vec<Value>, input: &Value) -> Value {
    let mut profiles = Vec::new();
    let mut facts = Vec::new();
    let mut counts = json!({"l2":0});
    if input["canRecallFacts"] == true && input["policy"]["canRecallFacts"] != false {
        counts["l1"] = 0.into();
        counts["archived"] = 0.into();
    }
    if input["canReadHistory"] == true && input["policy"]["canReadHistory"] != false {
        counts["l0"] = 0.into();
    }
    for mut row in rows {
        if row["ok"] != true {
            return row;
        }
        for (k, total) in counts.as_object_mut().unwrap() {
            *total = (total.as_u64().unwrap_or(0) + row["counts"][k].as_u64().unwrap_or(0)).into();
        }
        if let Value::Array(items) = row["profiles"].take() {
            profiles.extend(items);
        }
        if let Value::Array(items) = row["facts"].take() {
            facts.extend(items);
        }
    }
    profiles.sort_by(|a, b| {
        crate::js::js_to_number(&b["affinity"])
            .total_cmp(&crate::js::js_to_number(&a["affinity"]))
            .then_with(|| b["msgCount"].as_u64().cmp(&a["msgCount"].as_u64()))
            .then_with(|| b["lastSeenAt"].as_u64().cmp(&a["lastSeenAt"].as_u64()))
    });
    profiles.truncate(60);
    facts.sort_by_key(|v| std::cmp::Reverse((v["updated_at"].as_u64(), v["id"].as_u64())));
    facts.truncate(
        if input["request"]["query"]["q"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            35
        } else {
            50
        },
    );
    let mut out = json!({"ok":true,"counts":counts});
    out["profiles"] = profiles.into();
    if counts.get("l1").is_some() {
        out["facts"] = facts.into();
    }
    out
}
