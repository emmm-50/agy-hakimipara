//! A caller can select only public labels supplied by the trusted launch
//! configuration. No binary path, environment or CLI flags cross this boundary.
use super::{Host, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Models {
    names: Vec<String>,
    catalog: Option<Vec<String>>,
    efforts: Vec<String>,
    selected: BTreeMap<String, Value>,
    persist: bool,
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

fn effort(e: &str) -> bool {
    matches!(e, "low" | "medium" | "high" | "xhigh" | "max" | "none")
}
fn embedded(s: &str) -> Option<&str> {
    s.rsplit_once('-')
        .map(|(_, e)| e)
        .filter(|e| effort(e) && *e != "none")
}

fn choices(
    cfg: &Value,
    field: &str,
    default: &str,
    valid: fn(&str) -> bool,
) -> Result<Vec<String>> {
    let mut out = vec![];
    if !default.is_empty() {
        out.push(default.to_owned());
    }
    if let Some(value) = cfg.get(field) {
        for item in value.as_array().ok_or("invalid_catalog")? {
            let s = item
                .as_str()
                .filter(|s| valid(s))
                .ok_or("invalid_catalog")?;
            if !out.iter().any(|v| v == s) {
                out.push(s.to_owned());
            }
        }
    }
    Ok(out)
}

impl Models {
    pub(super) fn open(cfg: &Value, db: Option<&Connection>) -> Result<Self> {
        let name = cfg["model"].as_str().unwrap_or("");
        if !name.is_empty() && !label(name) {
            return Err("invalid_model");
        }
        let level = embedded(name)
            .or_else(|| cfg["effort"].as_str())
            .unwrap_or("none");
        if !effort(level) {
            return Err("invalid_effort");
        }
        let mut this = Self {
            names: choices(cfg, "allowedModels", name, label)?,
            efforts: choices(cfg, "allowedEfforts", level, effort)?,
            persist: cfg["persistConsoleSettings"] == true,
            ..Default::default()
        };
        this.apply_catalog(&cfg["agyCatalog"]);
        if !name.is_empty() {
            this.selected
                .insert("".into(), json!({"model":name,"reasoningEffort":level}));
        }
        if this.persist
            && cfg["fixedBackendModel"] != true
            && cfg["permissions"]["canManageModels"] == true
            && cfg["policy"]["canManageModels"] != false
        {
            let db = db.ok_or("persistent_sessions_required")?;
            let load = || -> rusqlite::Result<Vec<(String, String, String)>> {
                db.execute_batch("CREATE TABLE IF NOT EXISTS console_models_v1(scope TEXT PRIMARY KEY, model TEXT NOT NULL, effort TEXT NOT NULL) WITHOUT ROWID")?;
                let mut s = db.prepare("SELECT scope,model,effort FROM console_models_v1")?;
                let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.collect()
            };
            let mut rows = load().map_err(|_| "settings_store_failed")?;
            if let Some(seeds) = cfg["initialSessionModels"].as_object() {
                // Restore once. Subsequent "inherit" and overrides take precedence.
                let tx = db
                    .unchecked_transaction()
                    .map_err(|_| "settings_store_failed")?;
                tx.execute_batch("CREATE TABLE IF NOT EXISTS console_models_seeded_v1(id INTEGER PRIMARY KEY CHECK(id=1))").map_err(|_|"settings_store_failed")?;
                if tx
                    .execute(
                        "INSERT OR IGNORE INTO console_models_seeded_v1 VALUES(1)",
                        [],
                    )
                    .map_err(|_| "settings_store_failed")?
                    == 1
                {
                    for (scope, entry) in seeds {
                        let mut req = super::input::request(cfg, scope, "console", 0);
                        if crate::sessions::canonical(scope).as_deref() != Some(scope)
                            || !crate::session_policy::apply(&mut req, &mut None)
                        {
                            continue;
                        }
                        let (Some(name), Some(level)) =
                            (entry["model"].as_str(), entry["reasoningEffort"].as_str())
                        else {
                            continue;
                        };
                        if this.validate(name, level).is_ok() {
                            tx.execute(
                                "INSERT OR IGNORE INTO console_models_v1 VALUES(?,?,?)",
                                [scope.as_str(), name, level],
                            )
                            .map_err(|_| "settings_store_failed")?;
                        }
                    }
                }
                tx.commit().map_err(|_| "settings_store_failed")?;
                rows = load().map_err(|_| "settings_store_failed")?;
            }
            for (key, name, level) in rows {
                if !key.is_empty() {
                    let mut req = super::input::request(cfg, &key, "console", 0);
                    if !crate::session_policy::apply(&mut req, &mut None) {
                        continue;
                    }
                }
                if let Ok(value) = this.validate(&name, &level) {
                    this.selected.insert(key, value);
                } else if this.catalog.is_some()
                    && cfg.get("allowedModels").is_none()
                    && cfg["agyCatalog"]["restricted"] != true
                    && label(&name)
                    && effort(&level)
                    && embedded(&name).is_none_or(|e| e == level)
                {
                    // Keep previously saved overrides on a transient catalog change.
                    this.selected
                        .insert(key, json!({"model":name,"reasoningEffort":level}));
                }
            }
        }
        Ok(this)
    }
    fn apply_catalog(&mut self, entry: &Value) {
        if entry["cached"] == true {
            let ids = entry["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["id"].as_str().filter(|s| label(s)).map(str::to_owned))
                .collect();
            self.catalog = Some(ids);
        }
    }
    fn validate(&self, name: &str, level: &str) -> Result<Value> {
        if !self
            .catalog
            .as_ref()
            .unwrap_or(&self.names)
            .iter()
            .any(|m| m == name)
        {
            return Err("model_denied");
        }
        let level = if let Some(fixed) = embedded(name) {
            if level != fixed && level != "none" {
                return Err("effort_mismatch");
            }
            fixed
        } else {
            if self.catalog.is_some() && level != "none"
                || self.catalog.is_none()
                    && (level == "max" || !self.efforts.iter().any(|e| e == level))
            {
                return Err("effort_denied");
            }
            level
        };
        Ok(json!({"model":name,"reasoningEffort":level}))
    }
    pub(super) fn selection(&self, key: &str) -> Option<&Value> {
        self.selected.get(key).or_else(|| self.selected.get(""))
    }
}

impl Host {
    pub fn set_agy_catalog(&mut self, entry: &Value) {
        self.models.apply_catalog(entry);
    }
    pub fn valid_model_label(id: &str) -> bool {
        label(id)
    }

    pub(super) fn model_settings(&mut self, input: &Value, post: bool) -> Result<Value> {
        let key = input["key"].as_str().unwrap_or_default();
        let allowed = self.config["fixedBackendModel"] != true
            && input["canManageModels"] == true
            && input["policy"]["canManageModels"] != false;
        if input["canReadStatus"] != true || (post && !allowed) {
            return Err("console_denied");
        }
        let models = &mut self.models;
        let current = models.selection(key).unwrap_or(&Value::Null);
        if post {
            let body = &input["request"]["body"];
            if !body.as_object().is_some_and(|v| {
                v.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "model"
                            | "reasoningEffort"
                            | "effort"
                            | "key"
                            | "scope"
                            | "sessionKey"
                            | "groupId"
                            | "inherit"
                    )
                })
            }) {
                return Err("invalid_model_request");
            }
            let inherit = body["inherit"] == true && !key.is_empty();
            let next = if inherit {
                None
            } else {
                let level = body.get("reasoningEffort").or_else(|| body.get("effort"));
                if level.is_none() && body.get("model").is_none() {
                    return Err("invalid_model_request");
                }
                let name = body
                    .get("model")
                    .unwrap_or(&current["model"])
                    .as_str()
                    .ok_or("invalid_model")?;
                let level = match level {
                    Some(v) => v.as_str().ok_or("invalid_effort")?,
                    None => embedded(name)
                        .or_else(|| current["reasoningEffort"].as_str())
                        .unwrap_or("none"),
                };
                Some(models.validate(name, level)?)
            };
            if models.persist {
                let db = self
                    .sessions
                    .persistent_db()
                    .ok_or("persistent_sessions_required")?;
                if let Some(v) = &next {
                    db.execute(
                        "INSERT OR REPLACE INTO console_models_v1 VALUES(?,?,?)",
                        [
                            key,
                            v["model"].as_str().unwrap(),
                            v["reasoningEffort"].as_str().unwrap(),
                        ],
                    )
                } else {
                    db.execute("DELETE FROM console_models_v1 WHERE scope=?", [key])
                }
                .map_err(|_| "settings_store_failed")?;
            }
            if let Some(v) = next {
                models.selected.insert(key.into(), v);
            } else {
                models.selected.remove(key);
            }
        }
        let Some(current) = models.selection(key) else {
            return Ok(json!({"ok":false,"status":501,"error":"model_not_configured"}));
        };
        let mut out = json!({"ok":true,"backend":"rust-offline","catalogSource":"configured","catalogProbed":false,"readOnly":!allowed,
            "models":models.names.iter().map(|name|json!({"id":name,"name":name})).collect::<Vec<_>>(),
            "options":models.efforts,"model":current["model"],"reasoningEffort":current["reasoningEffort"],"key":key,
            "inherited":!key.is_empty()&&!models.selected.contains_key(key)});
        if let Some(ids) = &models.catalog {
            out["models"] = json!(ids
                .iter()
                .map(|id| json!({"id":id,"name":id}))
                .collect::<Vec<_>>());
            out["options"] = json!(["none"]);
            out["catalogProbed"] = true.into();
            out["catalogSource"] = "agy-cli".into();
            out["backend"] = "agy-cli".into();
        }
        if post {
            out["effective"] = "next_turn".into();
        }
        Ok(out)
    }
}
