//! Bounded, process-local counters only. Never retain a request, response,
//! model fragment, tool argument, error string or correlation identifier.
mod savings;
use crate::{
    audit::LABELS,
    js::{js_to_number, num_json, safe_seq_i64},
};
use hakimi_bm25::prompt::{aggregate_prompt_audit, AuditEntryTotals, SectionTotals};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};

struct Sample {
    key: String,
    time: i64,
    totals: AuditEntryTotals,
}
impl Sample {
    fn from_audit(key: &str, time: i64, audit: &Value) -> Option<Self> {
        let total_tokens = audit["totalTokens"].as_f64()?;
        let mut sections = Vec::new();
        for row in audit["breakdown"].as_array()? {
            let index = LABELS.iter().position(|(id, _)| row["id"] == *id)?;
            sections.push(SectionTotals {
                index,
                chars: row["chars"].as_f64()?,
                tokens: row["tokens"].as_f64()?,
            });
        }
        Some(Self {
            key: key.into(),
            time,
            totals: AuditEntryTotals {
                total_tokens,
                sections,
            },
        })
    }
    fn render(&self) -> Value {
        let tokens = self.totals.total_tokens;
        let mut chars = 0.;
        let breakdown:Vec<_>=self.totals.sections.iter().map(|row|{
            let (id,label)=LABELS[row.index];
            chars+=row.chars;
            let pct=if tokens>0.{(row.tokens/tokens*1000.).round()/10.}else{0.};
            json!({"id":id,"label":label,"chars":num_json(row.chars),"tokens":num_json(row.tokens),"pct":num_json(pct)})
        }).collect();
        let top = breakdown.first().filter(|_| tokens > 0.);
        json!({"key":self.key,"time":self.time,"totalTokens":num_json(tokens),"totalChars":num_json(chars),
               "breakdown":breakdown,"topSection":top})
    }
}

#[derive(Default)]
pub(crate) struct Activity {
    audits: VecDeque<Sample>,
    tools: VecDeque<Value>,
}
impl Activity {
    pub(crate) fn service(&mut self, key: &str, tool: &str, time: i64, ok: bool) {
        self.tools
            .push_front(json!({"time":time,"key":key,"type":"result","tool":tool,"ok":ok}));
        self.tools.truncate(500);
    }
    pub(crate) fn record(&mut self, input: &Value, output: &Value) {
        let (Some(key), Some(time)) = (input["key"].as_str(), safe_seq_i64(input.get("now")))
        else {
            return;
        };
        match input["op"].as_str() {
            Some("toolCall") => {
                let Some(tool) = input["tool"]["name"].as_str() else {
                    return;
                };
                if crate::tool_bridge::operation(tool).is_none() {
                    return;
                }
                let ok = output["ok"] == true && output.get("error").is_none();
                self.service(key, tool, time, ok);
            }
            Some("prepare") if input["recordUsage"] == true && output["status"] == "prepared" => {
                let turn = &output["turn"];
                let audit = turn
                    .get("audit")
                    .unwrap_or(&turn["result"]["context"]["audit"]);
                if let Some(sample) = Sample::from_audit(key, time, audit) {
                    self.audits.push_front(sample);
                    self.audits.truncate(40);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn read(&mut self, input: &Value, keys: &[String]) -> Option<Value> {
        let req = &input["request"];
        let path = req["path"].as_str()?;
        if path == "/api/socialV2/tool-log/clear" {
            if req["method"] != "POST"
                || input["canUseConsole"] != true
                || input["canReadToolLog"] != true
                || input["canClearToolLog"] != true
                || input["policy"]["canClearToolLog"] == false
                || input["policy"]["canReadToolLog"] == false
            {
                return Some(json!({"ok":false,"error":"console_denied"}));
            }
            let before = self.tools.len();
            self.tools
                .retain(|row| !keys.iter().any(|k| row["key"] == k.as_str()));
            return Some(json!({"ok":true,"removed":before-self.tools.len()}));
        }
        let (permission, default, cap) = match path {
            "/api/live/status" => ("canReadStatus", 150, 500),
            "/api/socialV2/tool-log" => ("canReadToolLog", 200, 500),
            "/api/usage/prompt-audit" | "/api/usage/savings-estimate" => ("canReadUsage", 20, 40),
            _ => return None,
        };
        if input["canUseConsole"] != true || input[permission] != true || req["method"] != "GET" {
            return Some(json!({"ok":false,"error":"console_denied"}));
        }
        let query = &req["query"];
        // GET filters belong to the query. Never let malformed or conflicting
        // filters fall back to the entire set of visible conversations.
        if req.get("query").is_some_and(|v| !v.is_object())
            || req
                .get("body")
                .is_some_and(|v| !v.as_object().is_some_and(|obj| obj.is_empty()))
            || query.get("groupId").is_some()
        {
            return Some(json!({"ok":false,"error":"invalid_console_request"}));
        }
        let n = js_to_number(&query["limit"]);
        let limit = if n.is_finite() && n != 0. {
            n.round().clamp(1., cap as f64) as usize
        } else {
            default
        };
        let mut allowed: HashSet<&str> = keys.iter().map(String::as_str).collect();
        for filter in [
            input.get("key"),
            query.get("key"),
            query.get("scope"),
            query.get("sessionKey"),
        ]
        .into_iter()
        .flatten()
        {
            if filter == "" {
                continue;
            }
            let Some(k) = filter.as_str().filter(|k| allowed.contains(*k)) else {
                return Some(json!({"ok":false,"error":"scope_mismatch"}));
            };
            allowed.retain(|&key| key == k);
        }
        Some(match path {
            "/api/live/status" => {
                let active: HashSet<_> = input["activeKeys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let sessions: Vec<_> = keys
                    .iter()
                    .filter(|k| allowed.contains(k.as_str()))
                    .map(|k| json!({"key":k,"running":active.contains(k.as_str())}))
                    .collect();
                let running = active.intersection(&allowed).count();
                json!({"ok":true,"backend":"rust-offline","status":{"backend":"rust-offline","activeTurns":running,"sessions":sessions},"sessionNames":{},"history":[],"historyAvailable":false})
            }
            "/api/socialV2/tool-log" => {
                let entries: Vec<_> = self
                    .tools
                    .iter()
                    .filter(|v| v["key"].as_str().is_some_and(|k| allowed.contains(k)))
                    .take(limit)
                    .collect();
                json!({"ok":true,"entries":entries})
            }
            _ => {
                let list: Vec<_> = self
                    .audits
                    .iter()
                    .filter(|s| allowed.contains(s.key.as_str()))
                    .collect();
                let totals: Vec<_> = list.iter().map(|s| s.totals.clone()).collect();
                let recent: Vec<_> = list.iter().take(limit).map(|s| s.render()).collect();
                let averages:Vec<_>=aggregate_prompt_audit(LABELS.len(),&totals).into_iter().map(|row|{
                    let (id,label)=LABELS[row.index];
                    json!({"id":id,"label":label,"avgTokens":num_json(row.avg_tokens),"avgChars":num_json(row.avg_chars),"avgPct":num_json(row.avg_pct)})
                }).collect();
                let savings = savings::estimate(input, &averages, list.len());
                if path == "/api/usage/savings-estimate" {
                    savings
                } else {
                    json!({"ok":true,"count":list.len(),"latest":recent.first(),"recent":recent,"averageBreakdown":averages,"savingsEstimate":savings})
                }
            }
        })
    }
}

impl Activity {
    pub(crate) fn reset(
        &self,
        input: &Value,
        keys: &[String],
        conn: Option<&rusqlite::Connection>,
    ) -> Value {
        if input["request"]["method"] != "POST"
            || input["request"]["path"] != "/api/tokens/reset"
            || input["canUseConsole"] != true
            || input["canReadUsage"] != true
            || input["canResetUsage"] != true
            || input["policy"]["canResetUsage"] == false
            || input["policy"]["canReadUsage"] == false
        {
            return json!({"ok":false,"error":"console_denied"});
        }
        let Some(conn) = conn else {
            return json!({"ok":false,"error":"history_disabled"});
        };
        let remove = || -> rusqlite::Result<usize> {
            let tx = conn.unchecked_transaction()?;
            crate::usage_records::init(&tx)?;
            let mut n = 0;
            for key in keys {
                n += tx.execute("DELETE FROM usage_turn_v1 WHERE scope=?1", [key])?;
            }
            tx.commit()?;
            Ok(n)
        };
        match remove() {
            Ok(n) => json!({"ok":true,"removed":n}),
            Err(_) => json!({"ok":false,"error":"history_failed"}),
        }
    }
}
