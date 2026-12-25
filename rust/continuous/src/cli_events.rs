//! Offline stream-json projection. A Flight retains only collector inputs and
//! normalized counters. Tool arguments, outputs and thinking are never replayed.
use crate::js::{js_to_number, js_trim, js_truthy, num_json};
use serde_json::{json, Value};
use std::collections::HashMap;

const INVALID: &str = "invalid_cli_events";
type Result = std::result::Result<(), &'static str>;

#[derive(Clone, Default)]
struct Step {
    text: String,
    done: bool,
    called: bool,
    returned: bool,
}

#[derive(Clone, Default)]
pub(crate) struct CliEvents {
    steps: HashMap<u64, Step>,
    events: Vec<Value>,
    model: Value,
    usage: Value,
    has_text: bool,
    has_done: bool,
    failed: bool,
    response: String,
    result_usage: Value,
}

fn model_name(v: &Value) -> Option<&str> {
    v.as_str().map(js_trim).filter(|s| !s.is_empty())
}

fn normalize(raw: &Value, model: &Value) -> Value {
    if !raw.is_object() {
        return Value::Null;
    }
    // audit::usage preserves explicit promptTokenCount and model verbatim.
    let mut normalized = crate::audit::usage(raw, model);
    if !normalized["promptTokenCount"].is_number() {
        normalized["promptTokenCount"] = Value::Null;
    }
    if model.is_null() && model_name(&raw["model"]).is_none() {
        normalized.as_object_mut().unwrap().remove("model");
    }
    normalized
}

fn add_usage(sum: &mut Value, next: Value) {
    if next.is_null() {
        return;
    }
    if sum.is_null() {
        *sum = next;
        return;
    }
    // Token buckets add, but context occupancy is the last positive sample.
    for key in [
        "input_tokens",
        "uncached_input_tokens",
        "cache_read_tokens",
        "cacheWriteTokens",
        "output_tokens",
        "thinking_tokens",
        "total_tokens",
    ] {
        sum[key] = num_json(js_to_number(&sum[key]) + js_to_number(&next[key]));
    }
    if js_to_number(&next["promptTokenCount"]) > 0.0 {
        sum["promptTokenCount"] = next["promptTokenCount"].clone();
    }
}

fn assistant(text: String) -> Value {
    json!({"type":"assistant/message","data":{"turn":1,"message":{
        "content":[{"type":"text","text":text}]
    }}})
}

impl CliEvents {
    pub(crate) fn reserve(&self, cuts: &mut crate::PreviewCuts<'_>) {
        for step in self.steps.values() {
            cuts.reserve(&step.text);
        }
        for event in &self.events {
            cuts.reserve(&event.to_string());
        }
        cuts.reserve(&self.response);
        cuts.reserve(&self.model.to_string());
    }
    fn update(&mut self, su: &Value) {
        let index = js_to_number(&su["step_index"]);
        let key = if index.is_finite() && index != 0.0 {
            index.to_bits()
        } else {
            0
        };
        let state = su["state"].as_str().unwrap_or_default();
        let done = state.eq_ignore_ascii_case("DONE");
        if su["step_type"] == "tool" {
            let finished = done || state.eq_ignore_ascii_case("ERROR");
            if !finished {
                let info = &su["tool_info"];
                let name = su["tool_name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| info["name"].as_str())
                    .unwrap_or_default();
                if !state.eq_ignore_ascii_case("ACTIVE") || name.is_empty() {
                    return;
                }
                // Only check presence as in emitToolCallForStep, never retain values.
                if name == "call_mcp_tool"
                    && !["ServerName", "serverName", "ToolName", "toolName"]
                        .iter()
                        .any(|&k| js_truthy(&info["parameters"][k]))
                {
                    return;
                }
            }
            let step = self.steps.entry(key).or_default();
            if !step.called {
                step.called = true;
                self.events
                    .push(json!({"type":"tool/call","data":{"turn":1}}));
            }
            if finished && !step.returned {
                step.returned = true;
                self.events
                    .push(json!({"type":"tool/result","data":{"turn":1}}));
            }
        } else if su["step_type"] == "agent_response" {
            let step = self.steps.entry(key).or_default();
            if step.done {
                return;
            }
            if let Some(delta) = su["text_delta"].as_str() {
                step.text.push_str(delta);
            }
            if done {
                step.done = true;
                self.has_done = true;
                if !step.text.is_empty() {
                    self.has_text = true;
                    self.events.push(assistant(std::mem::take(&mut step.text)));
                }
                add_usage(&mut self.usage, normalize(&su["usage"], &self.model));
            }
        }
    }

    fn feed(&mut self, turn: &Value, batch: &[Value]) {
        if let Some(name) = model_name(&turn["model"]) {
            self.model = name.into();
        }
        for msg in batch {
            match msg["event"].as_str() {
                Some("init") if self.model.is_null() => {
                    if let Some(name) = model_name(&msg["init"]["model"]) {
                        self.model = name.into();
                    }
                }
                Some("step_update") => self.update(&msg["step_update"]),
                Some("result") if msg["result"].is_object() => {
                    let result = &msg["result"];
                    self.failed = js_truthy(&result["status"])
                        && !result["status"]
                            .as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case("SUCCESS"));
                    self.response = result["response"].as_str().unwrap_or_default().to_owned();
                    self.result_usage = normalize(&result["usage"], &self.model);
                }
                _ => {}
            }
        }
    }

    fn finish(mut self, turn: &mut Value) {
        let failed = self.failed
            || turn
                .get("exitCode")
                .is_some_and(|v| v.as_f64() != Some(0.0))
            || ["timedOut", "spawnError", "thinkingGuardReason"]
                .iter()
                .any(|&k| js_truthy(&turn[k]));
        let kind = if failed {
            "error"
        } else if self.has_done || !self.response.is_empty() {
            "completed"
        } else {
            "empty"
        };
        if !self.has_text && !self.response.is_empty() {
            self.events.push(assistant(self.response));
        }
        self.events
            .insert(0, json!({"type":"turn/start","data":{"turn":1}}));
        self.events
            .push(json!({"type":"turn/end","data":{"turn":1,"reason":{"kind":kind}}}));
        if !failed {
            if self.usage.is_null() {
                self.usage = self.result_usage;
            } else if js_to_number(&self.usage["promptTokenCount"]) <= 0.0
                && js_to_number(&self.result_usage["promptTokenCount"]) > 0.0
            {
                self.usage["promptTokenCount"] = self.result_usage["promptTokenCount"].take();
            }
        }
        turn["events"] = Value::Array(self.events);
        turn["model"] = self.model;
        turn["usage"] = self.usage;
    }
}

pub(crate) fn append(slot: &mut Option<CliEvents>, turn: &Value) -> Result {
    let Some(batch) = turn["cliEvents"].as_array() else {
        *slot = None;
        return Err(INVALID);
    };
    slot.get_or_insert_with(CliEvents::default)
        .feed(turn, batch);
    Ok(())
}

pub(crate) fn project(slot: &mut Option<CliEvents>, turn: &mut Value) -> Result {
    if turn.get("cliEvents").is_some() {
        append(slot, turn)?;
        turn.as_object_mut().unwrap().remove("cliEvents");
    }
    if let Some(mut stream) = slot.take() {
        if !turn.is_null() && !turn.is_object() {
            return Err(INVALID);
        }
        stream.feed(turn, &[]);
        stream.finish(turn);
    }
    Ok(())
}
