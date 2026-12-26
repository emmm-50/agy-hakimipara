//! Host-local cards and per-session operator notes. Only the explicitly
//! enabled session owner supplies a connection for saving console edits.
mod affection;
mod snapshots;
mod social;
mod store;
mod wake;
use crate::{history_store::valid_scope, js::js_trim};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(crate) struct Settings {
    persist: bool,
    affection: Value,
    global: Value,
    base: Value,
    preset: Value,
    force_sync: bool,
    snapshots: BTreeMap<String, Vec<snapshots::Snapshot>>,
    silent: bool,
    inject_every: u64,
    roles: BTreeMap<String, String>,
    current: Option<String>,
    overrides: BTreeMap<String, String>,
    hints: BTreeMap<String, Value>,
    prompts: BTreeMap<String, (String, i64, i64)>,
    max_prompt: usize,
    max_card: usize,
}
pub(super) const HINTS: [&str; 2] = ["participationHintEnabled", "proactiveHintEnabled"];
type Result<T> = std::result::Result<T, &'static str>;
fn name(v: &Value) -> Result<&str> {
    let s = v.as_str().ok_or("invalid_role_name")?;
    let upper = s.to_ascii_uppercase();
    if s.is_empty()
        || s.encode_utf16().count() > 40
        || s == "README"
        || matches!(&*upper, "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '一'..='鿿'))
    {
        return Err("invalid_role_name");
    }
    Ok(s)
}
fn content(v: &Value) -> Result<String> {
    let text = v
        .as_str()
        .ok_or("invalid_role_content")?
        .replace("\r\n", "\n");
    let text = js_trim(&text);
    if text.is_empty() || text.len() > 65536 {
        return Err("invalid_role_content");
    }
    Ok(text.into())
}
fn prompt(v: &Value, max: usize) -> Result<String> {
    let mut s = v
        .as_str()
        .ok_or("invalid_prompt")?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    s.retain(|c| !matches!(c,'\0'..='\x08'|'\x0b'|'\x0c'|'\x0e'..='\x1f'|'\x7f'));
    let s = js_trim(&s);
    if s.encode_utf16().count() > max {
        return Err("prompt_too_long");
    }
    Ok(s.into())
}

impl Settings {
    fn new(config: &Value) -> Result<Self> {
        let mut settings = Self {
            global: json!({}),
            base: social::initial(config),
            affection: affection::defaults(),
            silent: config["roleMode"] == "silent" || config["roleState"]["mode"] == "silent",
            inject_every: config["role"]["injectEveryNWakes"]
                .as_u64()
                .filter(|v| *v > 0)
                .unwrap_or(12),
            max_prompt: config["initialPromptMaxChars"]
                .as_f64()
                .filter(|v| *v > 0.)
                .unwrap_or(2000.)
                .round()
                .clamp(100., 8000.) as usize,
            max_card: config["maxInjectChars"]
                .as_f64()
                .unwrap_or(8000.)
                .round()
                .clamp(1000., 20000.) as usize,
            ..Default::default()
        };
        settings.update_affection(&config["affectionConfig"], false)?;
        settings.legacy_preset(&config["legacyPreset"]);
        // With persistence enabled a reference can point to a saved card.
        // Validate these references after applying saved edits and deletions.
        let role_name = |settings: &Self, v: &Value| -> Result<String> {
            if config["persistConsoleSettings"] == true {
                Ok(name(v)?.into())
            } else {
                Ok(settings.existing(v)?.into())
            }
        };
        for field in ["roles", "roleOverrides", "initialPrompts"] {
            let Some(map) = config.get(field) else {
                continue;
            };
            for (k, v) in map.as_object().ok_or("invalid_settings")? {
                if field == "roles" {
                    name(&Value::String(k.clone()))?;
                    settings.roles.insert(k.clone(), content(v)?);
                } else if !valid_scope(k) {
                    return Err("invalid_key");
                } else if field == "roleOverrides" {
                    settings
                        .overrides
                        .insert(k.clone(), role_name(&settings, v)?);
                } else {
                    let s = prompt(v, settings.max_prompt)?;
                    if !s.is_empty() {
                        settings.prompts.insert(k.clone(), (s, 0, 0));
                    }
                }
            }
        }
        if !config["currentRole"].is_null() && config["currentRole"] != "" {
            settings.current = Some(role_name(&settings, &config["currentRole"])?);
        }
        if let Some(map) = config["wake"]["sessionHintOverrides"].as_object() {
            for (key, value) in map {
                if valid_scope(key) {
                    let mut hints = json!({});
                    for k in HINTS {
                        if let Some(v) = value[k].as_bool() {
                            hints[k] = v.into();
                        }
                    }
                    settings.hints.insert(key.clone(), hints);
                }
            }
        }
        Ok(settings)
    }

    // Only candidates for the host's current-policy filter. A saved
    // override can predate the first message for a conversation.
    pub(crate) fn scoped_keys(&self) -> impl Iterator<Item = &String> {
        self.overrides
            .keys()
            .chain(self.hints.keys())
            .chain(self.prompts.keys())
    }

    fn existing<'a>(&self, v: &'a Value) -> Result<&'a str> {
        let role = name(v)?;
        self.roles
            .contains_key(role)
            .then_some(role)
            .ok_or("unknown_role")
    }
    pub(crate) fn inject(&self, input: &mut Value) {
        let Some(key) = input["key"].as_str().map(str::to_owned) else {
            return;
        };
        self.apply_global(input);
        input["affectionConfig"] = self.affection.clone();
        // An in-flight turn retains its original config, but its authorization
        // is intersected with the current one again on confirmation.
        if self.global["tools"]["memory"] == false
            || input["policy"]["tools"]["memory"] == false
            || input["policy"]["socialV2"]["tools"]["memory"] == false
            || self.affection["enabled"] == false
            || self.affection["llmEvalEnabled"] == false
        {
            input["canAdjustAffection"] = false.into()
        }
        let owner = crate::js::js_to_string(&input["policy"]["ownerQQ"]);
        let exempt = input["op"] != "console"
            && !owner.is_empty()
            && key.strip_prefix("private:") == Some(&owner);
        input["roleState"]["mode"] = if self.silent && !exempt {
            "silent"
        } else {
            "active"
        }
        .into();
        if input["op"] == "console" {
            input["injectEveryNWakes"] = self.inject_every.into();
        }
        if input["op"] == "prepare" || input["op"] == "console" {
            // Project only this conversation's tri-state settings.
            input["wake"]["sessionHintOverrides"] = json!({});
            if let Some(entry) = self.hints.get(&key) {
                input["wake"]["sessionHintOverrides"][&key] = entry.clone();
            }
        }
        // The status page reports the global role, never the first
        // conversation's override. Only a prepared turn selects that override.
        let role = if input["op"] == "prepare" {
            self.overrides.get(&key).or(self.current.as_ref())
        } else {
            self.current.as_ref()
        };
        if let Some(role) = role {
            let text = &self.roles[role];
            input["sessionRole"] = role.clone().into();
            input["roleState"]["role"] = role.clone().into();
            if input["op"] == "prepare" {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut hash = DefaultHasher::new();
                (text, self.max_card).hash(&mut hash);
                input["contextRequest"]["roleCard"] = json!({"text":text,"revision":hash.finish().to_string(),"maxChars":self.max_card,"injectEveryNWakes":self.inject_every});
            }
        }
        if input["op"] == "prepare" {
            if let Some((text, _, _)) = self.prompts.get(&key) {
                input["contextRequest"]["initialPrompt"] = text.clone().into();
                input["contextRequest"]["initialPromptMaxChars"] = self.max_prompt.into();
            }
        }
    }

    fn handles(path: &str) -> bool {
        matches!(
            path,
            "/api/memory-v2/affection/config"
                | "/api/socialV2/config"
                | "/api/socialV2/custom-preset"
                | "/api/role"
                | "/api/role-mode"
                | "/api/socialV2/initial-prompt"
                | "/api/socialV2/session-hints"
        ) || path.starts_with("/api/roles")
    }
    fn dispatch(&mut self, input: &Value) -> Result<Value> {
        let (method, path, args) = super::params(input)?;
        let key = input["key"].as_str().ok_or("invalid_key")?;
        let permission = match path {
            "/api/memory-v2/affection/config"
                if method == "GET"
                    && input["canReadProfiles"] == true
                    && input["policy"]["canReadProfiles"] != false =>
            {
                "canReadProfiles"
            }
            "/api/memory-v2/affection/config" => "canWriteProfiles",
            "/api/socialV2/config" if method == "GET" => "canReadStatus",
            "/api/socialV2/config" | "/api/socialV2/custom-preset" => "canSetWakeConfig",
            "/api/socialV2/initial-prompt" => "canManageInitialPrompts",
            "/api/socialV2/session-hints" => "canSetWakeConfig",
            _ => "canManageRoles",
        };
        if input[permission] != true || input["policy"][permission] == false {
            return Err("console_denied");
        }
        if path == "/api/memory-v2/affection/config" {
            if !key.is_empty() {
                return Err("global_settings_only");
            }
            return self.affection_request(method, args);
        }
        // Settings bypass Sessions::exchange; consult the current policy
        // again before reading or replacing a conversation-specific value.
        if !key.is_empty() {
            let mut request = json!({"op":"console","key":key,"policy":input["policy"],
                "enabled":input["enabled"],"sessionAllowed":input["sessionAllowed"],
                "canSetWakeConfig":input["canSetWakeConfig"]});
            if !crate::session_policy::apply(&mut request, &mut None)
                || (path == "/api/socialV2/session-hints" && request["canSetWakeConfig"] != true)
            {
                return Err("console_denied");
            }
        }
        if path == "/api/socialV2/custom-preset" {
            if input["policy"]["tools"]["setWakeConfig"] == false
                || input["policy"]["socialV2"]["tools"]["setWakeConfig"] == false
            {
                return Err("console_denied");
            }
            return self.preset(input, method, args);
        }
        if path == "/api/socialV2/config" {
            return self.social_config(input, method, args);
        }
        if path == "/api/socialV2/session-hints" {
            if method != "POST" || !valid_scope(key) {
                return Err("console_denied");
            }
            if !HINTS.iter().any(|k| args.get(*k).is_some()) {
                return Err("missing_hint");
            }
            let mut entry = self.hints.get(key).cloned().unwrap_or_else(|| json!({}));
            let mut global = json!({});
            let mut effective = json!({});
            for k in HINTS {
                if let Some(v) = args.get(k) {
                    if v.is_null() {
                        entry.as_object_mut().unwrap().remove(k);
                    } else if v.is_boolean() {
                        entry[k] = v.clone();
                    } else {
                        return Err("invalid_hint");
                    }
                }
                global[k] = (input["wake"][k] != false).into();
                effective[k] = entry.get(k).unwrap_or(&global[k]).clone();
            }
            let mut overrides = json!({});
            if entry.as_object().unwrap().is_empty() {
                self.hints.remove(key);
            } else {
                overrides[key] = entry.clone();
                self.hints.insert(key.into(), entry.clone());
            }
            return Ok(
                json!({"ok":true,"key":key,"global":global,"effective":effective,"override":entry,"overrides":overrides}),
            );
        }
        if path == "/api/socialV2/initial-prompt" && method == "GET" && key.is_empty() {
            let mut entries:Vec<_>=self.prompts.iter().filter(|(scope,_)|{
                if input["authorizedPromptKeys"].as_array().is_some_and(|keys|!keys.iter().any(|k|k==scope.as_str())){return false;}
                let mut req=json!({"op":"console","key":scope,"policy":input["policy"]});
                crate::session_policy::apply(&mut req,&mut None)
            }).map(|(scope,(text,c,u))|json!({"key":scope,"createdAt":c,"updatedAt":u,"chars":text.encode_utf16().count(),"preview":snapshots::preview(text)})).collect();
            entries.sort_by_key(|e| std::cmp::Reverse(e["updatedAt"].as_i64()));
            return Ok(
                json!({"ok":true,"entries":entries,"maxChars":self.max_prompt,"writable":true}),
            );
        }
        if path == "/api/socialV2/initial-prompt" {
            if !valid_scope(key) {
                return Err("console_denied");
            }
            let now = input["now"].as_i64().ok_or("invalid_time")?;
            if method == "POST" {
                let s = if args["delete"] == true {
                    String::new()
                } else {
                    prompt(&args["text"], self.max_prompt)?
                };
                if crate::content_guard::sensitive(&s) {
                    return Err("unsafe_settings_text");
                }
                let chars = s.encode_utf16().count();
                if s.is_empty() {
                    self.prompts.remove(key);
                } else {
                    let created = self.prompts.get(key).map_or(now, |p| p.1);
                    self.prompts.insert(key.into(), (s, created, now));
                }
                return Ok(
                    json!({"ok":true,"key":key,"chars":chars,"exists":chars>0,"deleted":chars==0,"updatedAt":if chars>0{now}else{0},"maxChars":self.max_prompt}),
                );
            }
            if method != "GET" {
                return Err("unsupported_console_route");
            }
            let entry = self.prompts.get(key);
            return Ok(
                json!({"ok":true,"key":key,"text":entry.map_or("",|p|p.0.as_str()),"exists":entry.is_some(),"createdAt":entry.map_or(0,|p|p.1),"updatedAt":entry.map_or(0,|p|p.2),"maxChars":self.max_prompt,"writable":true}),
            );
        }
        let now = input["now"].as_i64().ok_or("invalid_time")?;
        let limits = json!({"nameMax":40,"contentMaxBytes":65536,"injectMaxChars":self.max_card});
        Ok(match (method, path) {
            ("GET", "/api/roles/snapshots") => {
                let role = name(&args["name"])?;
                json!({"ok":true,"name":role,"snapshots":self.history(role,false)})
            }
            ("POST", "/api/roles/rollback") => self.rollback(
                name(&args["name"])?,
                args["snapshotId"].as_str().ok_or("invalid_snapshot")?,
                now,
            )?,
            ("POST", "/api/role-mode") => {
                self.silent = match args["mode"].as_str() {
                    Some("silent") => true,
                    Some("active") => false,
                    _ => return Err("invalid_role_mode"),
                };
                json!({"ok":true,"roleMode":args["mode"]})
            }
            ("GET", "/api/roles") => {
                let mut overrides = json!({});
                if let Some(v) = self.overrides.get(key) {
                    overrides[key] = v.clone().into();
                }
                let summaries:Vec<_>=self.roles.iter().map(|(name,s)|json!({"name":name,"chars":s.encode_utf16().count(),"bytes":s.len(),"lines":s.lines().count(),"excerpt":s.chars().take(80).collect::<String>()})).collect();
                json!({"ok":true,"roles":self.roles.keys().collect::<Vec<_>>(),"summaries":summaries,"overrides":overrides,"current":self.current,"limits":limits})
            }
            ("GET", "/api/roles/content") => {
                let role = self.existing(&args["name"])?;
                let s = &self.roles[role];
                json!({"ok":true,"name":role,"content":s,"chars":s.encode_utf16().count(),"bytes":s.len(),"limits":limits})
            }
            ("POST", "/api/roles/create" | "/api/roles/update") => {
                let role = name(&args["name"])?;
                if self.roles.contains_key(role) == path.ends_with("/create") {
                    return Err("role_conflict");
                }
                let s = content(&args["content"])?;
                if crate::content_guard::sensitive(&s) {
                    return Err("unsafe_settings_text");
                }
                if path.ends_with("/update") && self.roles.get(role) != Some(&s) {
                    self.backup(role, "before_update", now)?;
                }
                let chars = s.encode_utf16().count();
                self.roles.insert(role.into(), s);
                json!({"ok":true,"role":role,"chars":chars})
            }
            ("POST", "/api/role" | "/api/roles/session") => {
                let raw = args.get("role").ok_or("missing_role")?;
                let role = if raw.is_null() || raw == "" {
                    None
                } else {
                    Some(self.existing(raw)?.to_owned())
                };
                if path == "/api/role" {
                    self.current = role.clone();
                } else if !valid_scope(key) {
                    return Err("invalid_key");
                } else if let Some(r) = role.as_ref() {
                    self.overrides.insert(key.into(), r.clone());
                } else {
                    self.overrides.remove(key);
                }
                json!({"ok":true,"key":key,"role":role})
            }
            ("POST", "/api/roles/rename") => {
                let from = self.existing(&args["from"])?;
                let to = name(&args["to"])?;
                if from != to {
                    if self.roles.contains_key(to) {
                        return Err("role_conflict");
                    }
                    let text = self.roles.remove(from).ok_or("unknown_role")?;
                    self.roles.insert(to.into(), text);
                    for value in self.overrides.values_mut().chain(self.current.iter_mut()) {
                        if value == from {
                            *value = to.into();
                        }
                    }
                }
                json!({"ok":true,"role":to,"renamed":from!=to})
            }
            ("POST", "/api/roles/delete") => {
                let role = self.existing(&args["name"])?;
                self.backup(role, "before_delete", now)?;
                let cleared = self.current.as_deref() == Some(role);
                if cleared {
                    self.current = None;
                }
                self.overrides.retain(|_, r| r != role);
                self.roles.remove(role);
                json!({"ok":true,"deleted":role,"clearedCurrent":cleared})
            }
            ("POST", "/api/roles/limit") => {
                self.max_card = args["maxInjectChars"]
                    .as_f64()
                    .ok_or("invalid_limit")?
                    .round()
                    .clamp(1000., 20000.) as usize;
                json!({"ok":true,"maxInjectChars":self.max_card,"limits":{"injectMaxChars":self.max_card}})
            }
            _ => return Err("unsupported_console_route"),
        })
    }
}

impl Settings {
    pub(crate) fn silent(&self) -> bool {
        self.silent
    }

    // Called only after the host has recognized and authorized the owner.
    // The normal settings dispatcher still enforces every console permission.
    pub(crate) fn owner_command(
        &mut self,
        input: &Value,
        command: &str,
        db: Option<&rusqlite::Connection>,
    ) -> Option<String> {
        let key = input["key"].as_str()?;
        let (path, body, success) = match command.trim() {
            "/status" => {
                if input["canReadStatus"] != true || input["policy"]["canReadStatus"] == false {
                    return Some("无权查看状态".into());
                }
                let role = self
                    .overrides
                    .get(key)
                    .or(self.current.as_ref())
                    .map_or("无", String::as_str);
                return Some(format!(
                    "会话 {key}；白名单 通过；角色 {role}；模式 {}",
                    if self.silent { "silent" } else { "active" }
                ));
            }
            "/silent" | "/quiet" => (
                "/api/role-mode",
                json!({"mode":"silent"}),
                "已进入静默模式".to_owned(),
            ),
            "/active" | "/speak" => (
                "/api/role-mode",
                json!({"mode":"active"}),
                "已退出静默模式".to_owned(),
            ),
            cmd if cmd == "/role" || cmd.starts_with("/role ") => {
                let r = cmd[5..].trim();
                if matches!(r, "" | "off" | "clear") {
                    ("/api/role", json!({"role":null}), "已清除角色".into())
                } else {
                    ("/api/role", json!({"role":r}), format!("已切换角色：{r}"))
                }
            }
            _ => return None,
        };
        let mut req = input.clone();
        req["request"] = json!({"method":"POST","path":path,"body":body});
        let out = self.dispatch_request(&req, db)?;
        Some(if out["ok"] == true {
            success
        } else if out["error"] == "unknown_role" {
            "角色不存在".into()
        } else {
            "设置未生效".into()
        })
    }
}
