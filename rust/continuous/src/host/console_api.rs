//! Trusted local control requests. No HTTP server or implicit default scope.
use super::{Host, Result};
use crate::{console, sessions::canonical};
use rusqlite::Connection;
use serde_json::{json, Value};

impl Host {
    fn console_input(&self, key: &str, req: &Value) -> Result<Value> {
        let mut input = self.request(key, "console");
        if input["canUseConsole"] != true {
            return Err("console_denied");
        }
        if !key.is_empty() && !crate::session_policy::apply(&mut input, &mut None) {
            return Err("console_denied");
        }
        input["request"] = req.clone();
        Ok(input)
    }
    pub(super) fn console(&mut self, cmd: Value, db: Option<&Connection>) -> Result<String> {
        if console::update_disabled(&cmd) {
            return Ok(
                json!({"ok":false,"status":403,"error":"online_updates_disabled"}).to_string(),
            );
        }
        let req = &cmd["request"];
        let key = match cmd.get("key") {
            None => String::new(),
            Some(v) => canonical(v.as_str().ok_or("invalid_key")?).ok_or("invalid_key")?,
        };
        let mut input = self.console_input(&key, req)?;
        let (method, path, _) = console::params(&input)?;
        let read = method == "GET";
        let path = path.to_owned();
        let keys = if key.is_empty() {
            self.keys
                .iter()
                .filter(|k| self.allowed(k))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![key.clone()]
        };
        input["activeKeys"] = json!(keys
            .iter()
            .filter(|k| self.sessions.flight(k).is_some())
            .collect::<Vec<_>>());
        if let Some(v) = self.activity.read(&input, &keys) {
            return Ok(v.to_string());
        }
        let aggregate = read
            && key.is_empty()
            && matches!(
                path.as_str(),
                "/api/sessions"
                    | "/api/socialV2/states"
                    | "/api/roles"
                    | "/api/tokens/summary"
                    | "/api/tokens/series"
                    | "/api/tokens/recent"
            );
        if !aggregate {
            if let Some(out) = self.settings.handle(&input) {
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
                return Ok(console::view(&mut projected).0.to_string());
            }
            let mut projected = console::project(&input)?;
            projected["consoleRead"] = read.into();
            let mut reply = self.call(projected, db)?;
            if !read && reply.value["ok"] == true {
                self.due.remove(&key);
                if !self.keys.contains(&key) {
                    self.keys.push_back(key);
                }
            }
            console::finish(req, &mut reply.value);
            return crate::encode(&reply.value, reply.escapes).map_err(|_| "processing_failed");
        }
        if path != "/api/roles" {
            console::project(&input)?;
        }
        let mut rows = Vec::new();
        if path == "/api/roles" && keys.is_empty() {
            rows.push(
                self.settings
                    .handle(&input)
                    .ok_or("unsupported_console_route")?,
            );
        }
        for k in keys {
            let scoped = self.console_input(&k, req)?;
            let row = if let Some(v) = self.settings.handle(&scoped) {
                v
            } else {
                let mut projected = console::project(&scoped)?;
                projected["consoleRead"] = true.into();
                self.call(projected, db)?.value
            };
            rows.push(row);
        }
        let mut value = console::aggregate(&path, rows);
        console::finish(req, &mut value);
        Ok(value.to_string())
    }
}
