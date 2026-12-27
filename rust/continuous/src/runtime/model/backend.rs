//! One trusted process protocol for the lifetime of an instance.
use super::{Result, Value};

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum Backend {
    Agy,
    Codex,
    Dsh,
}

impl Backend {
    pub(crate) fn parse(cfg: &Value) -> Result<Self> {
        let backend = match cfg.get("backend") {
            None => Self::Agy,
            Some(v) if v == "agy" => Self::Agy,
            Some(v) if v == "codex" => Self::Codex,
            Some(v) if v == "dsh" => Self::Dsh,
            _ => return Err("invalid_model_backend"),
        };
        if backend != Self::Agy {
            if cfg["model"].as_str().is_none_or(str::is_empty) {
                return Err("missing_backend_model");
            }
            if cfg.get("mode").is_some_and(|v| v != backend.mode()) {
                return Err("invalid_model_mode");
            }
            if let Some(level) = cfg.get("effort") {
                if !level
                    .as_str()
                    .is_some_and(|v| backend.efforts().contains(&v))
                {
                    return Err("invalid_effort");
                }
            }
            if cfg.get("mcp").is_some_and(|v| !v.is_boolean()) {
                return Err("invalid_model_mcp");
            }
        }
        Ok(backend)
    }
    pub(crate) fn efforts(self) -> &'static [&'static str] {
        match self {
            Self::Agy => &[],
            Self::Codex => &["none", "low", "medium", "high", "xhigh"],
            Self::Dsh => &["none", "low", "high", "max"],
        }
    }

    pub(crate) fn apply(self, config: &mut Value, model: &Value) -> Result<()> {
        if config.is_null() {
            *config = serde_json::json!({});
        }
        if !config.is_object() {
            return Err("invalid_config");
        }
        if self != Self::Agy {
            // Legacy labels and persistent overrides belong to the AGY catalog.
            config["fixedBackendModel"] = true.into();
            config["effort"] = model["effort"].as_str().unwrap_or("none").into();
        } else if let Some(level) = model.get("effort") {
            config["effort"] = level.clone();
        }
        config["model"] = model
            .get("model")
            .cloned()
            .unwrap_or_else(|| super::super::DEFAULT_MODEL.into());
        Ok(())
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
        }
    }
    pub(super) fn mode(self) -> &'static str {
        match self {
            Self::Agy | Self::Codex => "stream",
            Self::Dsh => "print",
        }
    }
}
