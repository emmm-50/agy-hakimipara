//! Process-local state for the explicit JSONL sessions mode.
use crate::js::{js_to_string, js_trim, num, num_json};
use crate::PreviewCuts;
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub struct Sessions {
    states: HashMap<String, Saved>,
    seen: VecDeque<String>,
}

fn canonical(raw: &str) -> Option<String> {
    let (kind, digits) = js_trim(raw).split_once(':')?;
    if !matches!(kind, "group" | "private") || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = digits.parse::<u64>().ok()?;
    (n > 0 && n <= MAX_SAFE_INTEGER as u64).then(|| format!("{kind}:{n}"))
}

fn initial(wake: &Value) -> Value {
    let setting = |field: &str, fallback: f64| {
        let n = num(wake.get(field));
        if n.is_nan() || n == 0. {
            fallback
        } else {
            n
        }
    };
    let active = wake["defaultMode"] == "active";
    let keywords: Vec<_> = wake["recommendedKeywords"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            if v.is_null() {
                "null".into()
            } else {
                js_to_string(v)
            }
        })
        .collect();
    let config = json!({
        "mode":if active {"active"} else {"diving"}, "infinite":true, "sleepUntil":null,
        "triggers":{
            "atMention":wake["recommendedAtMention"] != false,
            "nameMention":wake["recommendedNameMention"] != false,
            "speakerIds":[], "keywords":keywords,
            "question":wake["recommendedQuestion"] != false,
            "poke":wake["recommendedPoke"] != false, "anyMessage":active,
            "probability":num_json(setting("recommendedProbability",0.).clamp(0.,1.))
        },
        "batchWindowMs":num_json(setting("batchWindowMs",8000.).max(1000.)),
        "directBatchWindowMs":num_json(setting("directBatchWindowMs",1500.).clamp(300.,8000.)),
        "lastWakeAt":0, "wakeCount":0, "noActionCount":0, "confirmedAt":0, "confirmedBy":"default"
    });
    json!({
        "wakeConfig":config, "recentMessages":[], "unread":[], "lastWakeReason":"",
        "lastAiReplyAt":0, "lastActionAt":0, "bootstrapSent":false,
        "wakeTimes":[], "sendTimes":[], "stickerCollectTimes":[],
        "pendingWakeTimer":null, "pendingWakeFirstAt":0, "sleepTimer":null,
        "replyCheckTimer":null, "proactiveTimer":null, "rateLimitRetryTimer":null,
        "lastIncomingAt":0, "preSleepWaitSatisfiedAt":0, "preSleepWaitObservedAt":0,
        "preSleepWaitAccumMs":0, "lastUnreadSeq":0, "lastReadThroughSeq":0,
        "modelSeenSeqs":[], "activeTopics":[], "pendingThoughts":[], "memberImpressions":{},
        "mutedUntil":0, "postMuteWaitExplicitAt":false
    })
}

fn bound_to(value: &Value, key: &str) -> bool {
    ["key", "scope", "sessionKey"].iter().all(|&field| {
        value
            .get(field)
            .is_none_or(|v| v.as_str().and_then(canonical).as_deref() == Some(key))
    })
}

fn admissible(input: &Value, key: &str) -> bool {
    let event = &input["event"];
    if !bound_to(input, key)
        || !bound_to(event, key)
        || !bound_to(&input["turn"], key)
        || !bound_to(&input["contextRequest"], key)
        || !bound_to(&input["quote"], key)
        || !bound_to(&input["st"], key)
        || input.get("seenMessageIds").is_some()
        || ["groupEntries", "allowedGroupIds", "sharedEntries"]
            .iter()
            .any(|&field| input["contextRequest"].get(field).is_some())
    {
        return false;
    }
    if let Some(group) = event.get("group_id").filter(|v| !v.is_null()) {
        if canonical(&format!("group:{}", js_to_string(group))).as_deref() != Some(key) {
            return false;
        }
    }
    if key.starts_with("private:") {
        let uid = event
            .get("user_id")
            .filter(|v| !v.is_null())
            .or_else(|| event["sender"].get("user_id").filter(|v| !v.is_null()));
        if let Some(uid) = uid {
            return canonical(&format!("private:{}", js_to_string(uid))).as_deref() == Some(key);
        }
    }
    true
}

// The only lossy JS slice persisted by the turn is sent_records' 200th
// UTF-16 unit. Store just that unit, never a request-local private-use marker.
struct Saved {
    state: Value,
    tails: Vec<(usize, u16)>,
}

impl Saved {
    fn capture(mut state: Value, escapes: &[(char, u16)]) -> Self {
        let mut tails = Vec::new();
        if !escapes.is_empty() {
            for (i, msg) in state["recentMessages"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if msg["isSelf"] != true {
                    continue;
                }
                let last = msg["text"].as_str().and_then(|s| s.chars().next_back());
                if let Some(&(_, unit)) = escapes.iter().find(|(c, _)| Some(*c) == last) {
                    for field in ["text", "plain"] {
                        if let Value::String(text) = &mut msg[field] {
                            text.pop();
                        }
                    }
                    tails.push((i, unit));
                }
            }
        }
        Self { state, tails }
    }

    fn restore(&self, input: &mut Value) -> Vec<(char, u16)> {
        // Keep the committed state intact until processing and encoding succeed.
        input["st"] = self.state.clone();
        let mut cuts = PreviewCuts::new(input);
        for &(_, unit) in &self.tails {
            cuts.marker(unit);
        }
        let escapes = cuts.escapes;
        for &(i, unit) in &self.tails {
            let marker = escapes.iter().find(|(_, u)| *u == unit).unwrap().0;
            for field in ["text", "plain"] {
                if let Value::String(text) = &mut input["st"]["recentMessages"][i][field] {
                    text.push(marker);
                }
            }
        }
        escapes
    }
}

fn reject(code: &str) -> serde_json::Result<String> {
    serde_json::to_string(&json!({"error":code}))
}

impl Sessions {
    pub fn process(
        &mut self,
        mut input: Value,
        db: Option<&rusqlite::Connection>,
    ) -> serde_json::Result<String> {
        if !matches!(
            input["op"].as_str(),
            Some(
                "incoming"
                    | "enqueue"
                    | "fire"
                    | "resume"
                    | "deliver"
                    | "searchHistory"
                    | "listHistoryPage"
                    | "getHistoryContext"
            )
        ) {
            return reject("invalid_operation");
        }
        if input["sessionAllowed"] == false || input["enabled"] == false {
            return reject("session_denied");
        }
        let Some(key) = input["key"].as_str().and_then(canonical) else {
            return reject("invalid_key");
        };
        if !admissible(&input, &key) {
            return reject("scope_mismatch");
        }
        input["key"] = Value::String(key.clone());
        if matches!(
            input["op"].as_str(),
            Some("searchHistory" | "listHistoryPage" | "getHistoryContext")
        ) {
            return crate::process_with_history(input, db);
        }
        if !input["now"].is_number()
            || (matches!(input["op"].as_str(), Some("incoming" | "enqueue"))
                && !input["event"].is_object())
        {
            return reject("invalid_request");
        }
        let mut escapes = if let Some(saved) = self.states.get(&key) {
            if input.get("st").is_some() {
                return reject("state_override");
            }
            saved.restore(&mut input)
        } else {
            if let Some(seed) = input.get("st") {
                if !seed.is_object()
                    || [
                        "agentToken",
                        "auth",
                        "authorization",
                        "token",
                        "credentials",
                        "apiKey",
                        "lastInjectedAgentToken",
                        "sessionId",
                        "seenMessageIds",
                        "conversations",
                        "readyWake",
                    ]
                    .iter()
                    .any(|&f| seed.get(f).is_some())
                    || ["unread", "recentMessages"].iter().any(|&f| {
                        seed.get(f).is_some_and(|v| {
                            v.as_array()
                                .is_none_or(|items| items.iter().any(|m| !bound_to(m, &key)))
                        })
                    })
                {
                    return reject("invalid_seed");
                }
            } else {
                input["st"] = initial(&input["wake"]);
            }
            Vec::new()
        };

        let st = &input["st"];
        if input["op"] == "incoming"
            && (st["readyWake"].is_object()
                || crate::js::js_truthy(&st["pendingWakeTimer"])
                || st["pendingWakeReasons"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty()))
        {
            return reject("session_busy");
        }
        // A single ingest checks exactly one ID. Do not copy or expose the global FIFO.
        let event = &input["event"];
        let id = event
            .get("message_id")
            .filter(|v| !v.is_null())
            .or_else(|| event.get("msg_id"))
            .map(js_to_string)
            .filter(|s| !s.is_empty())
            .map(|id| format!("{key}:{id}"));
        if let Some(scoped) = id.as_ref().filter(|id| self.seen.contains(id)) {
            input["seenMessageIds"] = json!([scoped]);
        }
        let Ok(tx) = crate::history::transaction(&input, db) else {
            return reject("history_failed");
        };
        let Ok((mut output, new_escapes)) = crate::process_value(input, db) else {
            return reject("history_failed");
        };
        if !output["st"].is_object() {
            return reject("processing_failed");
        }
        escapes.extend(new_escapes);
        output.as_object_mut().unwrap().remove("seenMessageIds");
        output["key"] = Value::String(key.clone());
        let encoded = crate::encode(&output, escapes.clone())?;
        let saved = Saved::capture(output["st"].take(), &escapes);
        if tx.is_some_and(|t| t.commit().is_err()) {
            return reject("history_failed");
        }
        if output["stored"] == true {
            if let Some(scoped) = id {
                self.seen.push_back(scoped);
                if self.seen.len() > 500 {
                    self.seen.pop_front();
                }
            }
        }
        self.states.insert(key, saved);
        Ok(encoded)
    }
}
