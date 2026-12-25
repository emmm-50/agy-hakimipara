//! Host-local cards and per-session operator notes. Only the explicitly
//! enabled session owner supplies a connection for saving console edits.
mod store;
use crate::{history_store::valid_scope, js::js_trim};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(crate) struct Settings {
    persist: bool,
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
        self.overrides.keys().chain(self.hints.keys())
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
                input["contextRequest"]["roleCard"] = json!({"text":text,"revision":hash.finish().to_string(),"maxChars":self.max_card});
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
            "/api/role" | "/api/socialV2/initial-prompt" | "/api/socialV2/session-hints"
        ) || path.starts_with("/api/roles")
    }
    fn dispatch(&mut self, input: &Value) -> Result<Value> {
        let (method, path, args) = super::params(input)?;
        let key = input["key"].as_str().ok_or("invalid_key")?;
        let permission = match path {
            "/api/socialV2/initial-prompt" => "canManageInitialPrompts",
            "/api/socialV2/session-hints" => "canSetWakeConfig",
            _ => "canManageRoles",
        };
        if input[permission] != true || input["policy"][permission] == false {
            return Err("console_denied");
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
        let limits = json!({"nameMax":40,"contentMaxBytes":65536,"injectMaxChars":self.max_card});
        Ok(match (method, path) {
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
