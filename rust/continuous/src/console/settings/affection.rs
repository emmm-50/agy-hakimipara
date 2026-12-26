//! The old /api/memory-v2/affection/config endpoint is global. Only these
//! fields can be changed. Never project permissions or other startup settings.
use super::{Result, Settings};
use crate::js::num_json;
use serde_json::{json, Value};

const INVALID: &str = "invalid_affection_config";

pub(super) fn defaults() -> Value {
    json!({"enabled":true,"llmEvalEnabled":true,"autoBackgroundEval":false,
 "injectPromptStyle":true,"passiveWarmupCap":24,"maxStepGain":6,"maxStepDrop":8,
 "highDamperThreshold":40,"highDamperMultiplier":0.5,"negativeSpiralLimit":2,
 "negativeSpiralDecay":0.5,"dailyMaxDrop":12})
}

impl Settings {
    // Startup data can contain obsolete fields. API and database updates are
    // strict and applied to a copy so a bad last field cannot leave a partial edit.
    pub(super) fn update_affection(&mut self, patch: &Value, strict: bool) -> Result<()> {
        let Some(fields) = patch.as_object() else {
            return if strict { Err(INVALID) } else { Ok(()) };
        };
        let mut next = self.affection.clone();
        for (name, v) in fields {
            let (min, max, scale) = match name.as_str() {
                "enabled" | "llmEvalEnabled" | "autoBackgroundEval" | "injectPromptStyle" => {
                    if let Some(flag) = v.as_bool() {
                        next[name] = flag.into()
                    } else if strict {
                        return Err(INVALID);
                    }
                    continue;
                }
                "passiveWarmupCap" => (0., 40., 1.),
                "maxStepGain" => (1., 20., 10.),
                "maxStepDrop" => (1., 25., 10.),
                "highDamperThreshold" => (20., 90., 1.),
                "highDamperMultiplier" => (0.1, 1., 100.),
                "negativeSpiralLimit" => (1., 10., 1.),
                "negativeSpiralDecay" => (0.1, 0.9, 100.),
                "dailyMaxDrop" => (2., 50., 10.),
                _ if !strict => continue,
                _ => return Err(INVALID),
            };
            if v.is_null() {
                continue;
            }
            let num = v
                .as_f64()
                .or_else(|| v.as_str()?.trim().parse().ok())
                .filter(|v| v.is_finite());
            if let Some(n) = num {
                next[name] = num_json((n.clamp(min, max) * scale).round() / scale)
            } else if strict {
                return Err(INVALID);
            }
        }
        self.affection = next;
        Ok(())
    }
    pub(super) fn affection_request(&mut self, method: &str, args: &Value) -> Result<Value> {
        match method {
            "GET" => {}
            "POST" => self.update_affection(args, true)?,
            _ => return Err("unsupported_console_route"),
        }
        Ok(json!({"ok":true,"config":self.affection}))
    }
}
