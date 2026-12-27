//! The browser selects labels only. The operator binds each CLI and may
//! restrict its catalog further. Discoveries are scoped to one private login.
use super::{active, fail, read, save, settings, Result};
use crate::runtime::Backend;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

fn base(cfg: &Value) -> &Value {
    if cfg["runtime"]["model"] == "imported" {
        &cfg["config"]["legacyImport"]["startup"]["model"]
    } else {
        &cfg["runtime"]["model"]
    }
}

pub(super) fn native(cfg: &Value, name: &str) -> bool {
    let model = base(cfg);
    model.is_object() && model["backend"].as_str().unwrap_or("agy") == name
}

fn binary<'a>(cfg: &'a Value, name: &str) -> Option<&'a str> {
    let entry = if native(cfg, name) {
        cfg
    } else {
        &cfg["modelBackends"][name]
    };
    entry["modelBin"].as_str().filter(|s| {
        let path = Path::new(s);
        path.is_absolute()
            && path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
    })
}

#[derive(PartialEq, Eq)]
pub(crate) struct Source {
    pub bin: PathBuf,
    pub backend: Backend,
    pub scope: String,
    cache: PathBuf,
}

fn source(cfg: &Value, backend: Backend) -> Option<Source> {
    if cfg["persistentHome"] != true {
        return None;
    }
    let bin = binary(cfg, backend.name())?;
    let allow = &cfg["config"]["policy"]["allow"];
    let mut scopes = Vec::new();
    for (kind, alt) in [("group", "groups"), ("private", "privates")] {
        for id in allow
            .get(kind)
            .unwrap_or(&allow[alt])
            .as_array()
            .into_iter()
            .flatten()
        {
            let id = id
                .as_str()
                .map(str::to_owned)
                .or_else(|| id.as_u64().map(|n| n.to_string()))?;
            scopes.push(format!("{kind}:{id}"));
        }
    }
    // Never select an arbitrary account among multiple groups.
    let scope = if let Some(key) = cfg.get("modelCatalogScope") {
        let k = key.as_str()?;
        scopes.into_iter().find(|x| x == k)?
    } else {
        let mut groups = scopes.iter().filter(|k| k.starts_with("group:"));
        match (groups.next(), groups.next()) {
            (Some(one), None) => one.clone(),
            (None, None) if scopes.len() == 1 => scopes.remove(0),
            _ => return None,
        }
    };
    let hash = Sha256::digest(format!(
        "{}|{}|{}|{}",
        active().ok()?,
        backend.name(),
        bin,
        scope
    ));
    Some(Source {
        bin: bin.into(),
        backend,
        scope,
        cache: hakimi_continuous::data_root().join(format!("catalog-{hash:x}.json")),
    })
}

fn choices(cfg: &Value) -> Value {
    let mut out = Vec::new();
    for backend in [Backend::Agy, Backend::Codex, Backend::Dsh] {
        let name = backend.name();
        let src = source(cfg, backend);
        let cached = src.as_ref().and_then(|s| read(&s.cache).ok());
        let limits = &cfg["modelBackends"][name]["models"];
        let mut models = vec![];
        let catalog = cached.as_ref().unwrap_or(limits);
        if let Some(map) = catalog.as_object() {
            for (id, levels) in map {
                if !hakimi_continuous::Host::valid_model_label(id) {
                    continue;
                }
                let permitted =
                    |v: &Value, e: &str| v.as_array().is_some_and(|a| a.iter().any(|x| x == e));
                let mut efforts = vec![];
                for level in levels
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if !limits.is_null() && !permitted(&limits[id], level) {
                        continue;
                    }
                    if backend == Backend::Agy {
                        let allowed = &cfg["config"]["allowedModels"];
                        if !allowed.is_null()
                            && !permitted(allowed, id)
                            && base(cfg)["model"] != *id
                        {
                            continue;
                        }
                        if !matches!(level, "low" | "medium" | "high" | "xhigh" | "max" | "none") {
                            continue;
                        }
                    } else if !backend.efforts().contains(&level) {
                        continue;
                    }
                    efforts.push(level);
                }
                if !efforts.is_empty() {
                    models.push(json!({"id":id,"efforts":efforts}));
                }
            }
        } else if catalog.is_null() && native(cfg, name) && backend != Backend::Agy {
            if let Some(id) = base(cfg)["model"]
                .as_str()
                .filter(|id| hakimi_continuous::Host::valid_model_label(id))
            {
                models.push(json!({"id":id,"efforts":backend.efforts()}));
            }
        }
        let configured = if backend == Backend::Agy {
            let agy = &cfg["modelBackends"]["agy"];
            native(cfg, name)
                || (agy.get("model").is_none_or(|v| {
                    v.as_str()
                        .is_some_and(hakimi_continuous::Host::valid_model_label)
                }) && agy.get("effort").is_none_or(|v| {
                    matches!(
                        v.as_str(),
                        Some("none" | "low" | "medium" | "high" | "xhigh")
                    )
                }) && agy
                    .get("mode")
                    .is_none_or(|v| matches!(v.as_str(), Some("stream" | "print"))))
        } else {
            !models.is_empty() || src.is_some()
        };
        let available = configured && binary(cfg, name).is_some();
        out.push(json!({"backend":name,"available":available,"models":models,"canProbe":src.is_some(),"cached":cached.is_some(),"restricted":!limits.is_null()}));
    }
    Value::Array(out)
}

fn allowed(choices: &Value, choice: &Value) -> bool {
    let Some(body) = choice.as_object() else {
        return false;
    };
    choices.as_array().is_some_and(|items| {
        items.iter().any(|item| {
            if item["available"] != true || item["backend"] != choice["backend"] {
                return false;
            }
            if choice["backend"] == "agy" {
                return body.len() == 1;
            }
            body.len() == 3
                && item["models"].as_array().is_some_and(|models| {
                    models.iter().any(|model| {
                        model["id"] == choice["model"]
                            && model["efforts"]
                                .as_array()
                                .is_some_and(|levels| levels.contains(&choice["effort"]))
                    })
                })
        })
    })
}

pub(super) fn resolve(cfg: &mut Value) -> Result<()> {
    let Some(choice) = cfg.get("modelSelection").cloned() else {
        return Ok(());
    };
    // A catalog refresh must not strand a previously accepted launch choice
    // if the provider removes its label. Recheck any operator limits.

    let retained = choice["backend"].as_str().is_some_and(|b| {
        matches!(b, "codex" | "dsh")
            && binary(cfg, b).is_some()
            && choice["model"]
                .as_str()
                .is_some_and(hakimi_continuous::Host::valid_model_label)
            && Backend::parse(&choice).is_ok()
            && choice["effort"].is_string()
            && choice.as_object().is_some_and(|o| o.len() == 3)
            && (cfg["modelBackends"][b]["models"].is_null()
                || cfg["modelBackends"][b]["models"][choice["model"].as_str().unwrap()]
                    .as_array()
                    .is_some_and(|levels| levels.contains(&choice["effort"])))
    });
    if !retained && !allowed(&choices(cfg), &choice) {
        return Err(fail("model_selection_denied"));
    }
    let name = choice["backend"].as_str().unwrap();
    if name == "agy" && native(cfg, name) {
        return Ok(());
    }
    let bin = binary(cfg, name)
        .ok_or_else(|| fail("invalid_model_binary"))?
        .to_owned();
    // Retain timeouts, MCP policy and other common settings. Never transfer
    // AGY's stream mode or embedded effort suffix to the alternate CLI.
    let mut model = base(cfg).clone();
    if model.is_null() {
        model = json!({});
    }
    let fields = model
        .as_object_mut()
        .ok_or_else(|| fail("invalid_profile_transport"))?;
    for field in ["mode", "model", "effort"] {
        fields.remove(field);
    }
    fields.insert("backend".into(), name.into());
    if name == "agy" {
        let agy = &cfg["modelBackends"]["agy"];
        for field in ["mode", "model", "effort"] {
            if let Some(v) = agy.get(field) {
                fields.insert(field.into(), v.clone());
            }
        }
    } else {
        model["model"] = choice["model"].clone();
        model["effort"] = choice["effort"].clone();
    }
    cfg["modelBin"] = bin.into();
    cfg["runtime"]["model"] = model;
    Ok(())
}

#[derive(Default)]
pub(crate) struct Menu {
    profile: String,
    pub choices: Value,
    initial: Option<Value>,
    pub pending: Value,
}

impl Menu {
    pub fn agy(&self) -> &Value {
        self.choices
            .as_array()
            .and_then(|items| items.iter().find(|item| item["backend"] == "agy"))
            .unwrap_or(&Value::Null)
    }
    pub fn read_only(model: &Value) -> Self {
        let cfg = json!({"runtime":{"model":model}});
        Self {
            choices: choices(&cfg),
            ..Default::default()
        }
    }

    pub fn load() -> Result<Self> {
        let profile = active()?;
        let cfg = read(&settings(&profile))?;
        Ok(Self {
            profile,
            choices: choices(&cfg),
            initial: cfg.get("modelSelection").cloned(),
            pending: Value::Null,
        })
    }

    pub fn source(&self, name: &str) -> std::result::Result<Source, &'static str> {
        if active().ok().as_ref() != Some(&self.profile) {
            return Err("profile_changed");
        }
        let cfg = read(&settings(&self.profile)).map_err(|_| "profile_changed")?;
        let backend = match name {
            "agy" => Backend::Agy,
            "codex" => Backend::Codex,
            "dsh" => Backend::Dsh,
            _ => return Err("invalid_model_backend"),
        };
        source(&cfg, backend).ok_or("catalog_not_configured")
    }
    pub fn update(&mut self, src: &Source, data: Value) -> std::result::Result<(), &'static str> {
        if self.source(src.backend.name())? != *src {
            return Err("profile_changed");
        }
        let cfg = read(&settings(&self.profile)).map_err(|_| "profile_changed")?;
        super::write(&src.cache, data.to_string().as_bytes())
            .map_err(|_| "settings_store_failed")?;
        self.choices = choices(&cfg);
        Ok(())
    }
    pub fn select(
        &mut self,
        body: &Value,
        current: &Value,
    ) -> std::result::Result<(), &'static str> {
        let discard = body == &json!({"discard":true});
        if !discard && !allowed(&self.choices, body) {
            return Err("model_selection_denied");
        }
        let same = current["backend"] == body["backend"]
            && (body["backend"] == "agy"
                || current["model"] == body["model"]
                    && current["effort"].as_str().unwrap_or("none") == body["effort"]);
        let pending = if discard || same {
            Value::Null
        } else {
            body.clone()
        };
        let target = if pending.is_null() {
            self.initial.as_ref()
        } else {
            Some(&pending)
        };
        let path = settings(&self.profile);
        if active().as_ref().ok() != Some(&self.profile) {
            return Err("profile_changed");
        }
        let mut cfg = read(&path).map_err(|_| "settings_store_failed")?;
        let saved = if self.pending.is_null() {
            self.initial.as_ref()
        } else {
            Some(&self.pending)
        };
        if cfg.get("modelSelection") != saved {
            return Err("profile_changed");
        }
        if let Some(choice) = target {
            cfg["modelSelection"] = choice.clone();
            if !discard && !same && !allowed(&choices(&cfg), choice) {
                return Err("model_selection_denied");
            }
            resolve(&mut cfg.clone()).map_err(|_| "model_selection_denied")?;
        } else {
            cfg.as_object_mut()
                .ok_or("invalid_profile")?
                .remove("modelSelection");
        }
        save(&path, &cfg).map_err(|_| "settings_store_failed")?;
        self.pending = pending;
        Ok(())
    }
}
