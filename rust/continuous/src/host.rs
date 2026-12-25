//! Offline owner of the trusted envelope and fair session dispatch. No real
//! transport, background timer, credential, or CLI process is involved.
mod access;
mod commands;
mod console_api;
mod input;
mod models;
use crate::sessions::{Reply, Sessions};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};

type Result<T> = std::result::Result<T, &'static str>;

// Each operation retains its own UTF-16 marker namespace. Join already encoded
// JSON fragments only, never parse JS's escaped isolated high surrogates.
#[derive(Default)]
pub struct Output {
    pub result: String,
    pub tool_data: Option<Value>,
    pub effects: Vec<Effect>,
    pub pending: bool,
    pub console_status: Option<Value>,
    next: Option<i64>,
    timer: bool,
}
pub struct Effect {
    pub value: Value,
    pub reset: bool,
    pub encoded: String,
    cuts: Vec<(char, u16)>,
    pub result_json: Option<String>,
}

impl Effect {
    pub fn prompt(&self, stream: bool) -> String {
        let text = self.value["text"].as_str().unwrap_or_default();
        let mut cuts = crate::PreviewCuts::new(&self.value);
        let mut prompt = if text.encode_utf16().count() > 24_000 {
            let mut prefix = cuts.slice(text, 24_000);
            prefix.push_str(
                "\n\n[提示：上下文过长已截断，未读消息请调用 qq_get_unread_messages 读取]",
            );
            prefix
        } else {
            text.to_owned()
        };
        cuts.escapes.extend(&self.cuts);
        if stream {
            return crate::encode(&Value::String(prompt), cuts.escapes).expect("JSON prompt");
        }
        // argv is UTF-8, matching Node's replacement of unmatched surrogates.
        for (marker, _) in cuts.escapes {
            prompt = prompt.replace(marker, "�");
        }
        prompt
    }
}
impl Output {
    fn due(&mut self, at: i64) {
        self.next = Some(self.next.map_or(at, |old| old.min(at)));
    }
    fn effect(&mut self, body: Value, reply: &Reply) {
        let encoded = if body["plan"]["sticker"].is_object() {
            let mut visible = body.clone();
            visible["plan"].as_object_mut().unwrap().remove("wire");
            visible.to_string()
        } else {
            crate::encode(&body, reply.escapes.clone()).expect("JSON value")
        };
        let reset = reply.value["rotationReason"].is_string();
        let result_json = body
            .get("result")
            .map(|v| crate::encode(v, reply.escapes.clone()).expect("JSON result"));
        self.effects.push(Effect {
            result_json,
            value: body,
            reset,
            encoded,
            cuts: reply.escapes.clone(),
        });
    }
    pub fn render(&self, now: i64) -> String {
        let result = if self.result.is_empty() {
            "null"
        } else {
            &self.result
        };
        let tag = if self.timer {
            r#""event":"timer","#
        } else {
            ""
        };
        format!(
            r#"{{{tag}"ok":true,"now":{now},"nextDueAt":{},"result":{result},"effects":[{}]}}"#,
            json!(self.next),
            self.effects
                .iter()
                .map(|e| e.encoded.as_str())
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

pub struct Host {
    sessions: Sessions,
    models: models::Models,
    access: access::Access,
    commands: commands::Commands,
    prepared: HashMap<String, u64>,
    settings: crate::console::Settings,
    activity: crate::console::Activity,
    config: Value,
    keys: VecDeque<String>,
    persisted: Vec<String>,
    // Absent = state changed; None = idle. Never rewrite all idle databases on each CLI delta.
    due: HashMap<String, Option<i64>>,
    limit: usize,
    now: i64,
    cooldown: i64,
    next: Option<i64>,
}
impl Host {
    pub fn new(sessions: Sessions) -> Self {
        Self {
            sessions,
            access: Default::default(),
            commands: Default::default(),
            prepared: Default::default(),
            models: Default::default(),
            settings: Default::default(),
            activity: Default::default(),
            config: Value::Null,
            keys: VecDeque::new(),
            persisted: Vec::new(),
            due: HashMap::new(),
            limit: 2,
            now: 0,
            cooldown: 0,
            next: None,
        }
    }
    pub fn process(&mut self, value: Value, db: Option<&Connection>) -> serde_json::Result<String> {
        match self.dispatch(value, db) {
            Ok(out) => Ok(out.render(self.now)),
            Err(error) => serde_json::to_string(&json!({"ok":false,"error":error})),
        }
    }
    pub fn dispatch(
        &mut self,
        value: Value,
        db: Option<&Connection>,
    ) -> std::result::Result<Output, &'static str> {
        let out = self.handle(value, db)?;
        self.next = out.next;
        Ok(out)
    }
    pub fn overview_keys(&self, req: &Value) -> Vec<String> {
        let policy = &self.config["policy"];
        let mut keys = std::collections::BTreeSet::new();
        let filter = [
            req.get("key"),
            req["request"]["query"].get("key"),
            req["request"]["query"].get("scope"),
            req["request"]["query"].get("sessionKey"),
        ]
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            req["request"]["query"]
                .get("groupId")
                .map(|id| format!("group:{}", crate::js::js_to_string(id)))
        });
        for (kind, plural) in [("group", "groups"), ("private", "privates")] {
            for v in policy["allow"]
                .get(kind)
                .unwrap_or(&policy["allow"][plural])
                .as_array()
                .into_iter()
                .flatten()
                .chain(policy.get("ownerQQ").filter(|_| kind == "private"))
            {
                if let Some(key) =
                    crate::sessions::canonical(&format!("{kind}:{}", crate::js::js_to_string(v)))
                {
                    if self.allowed(&key) && filter.as_ref().is_none_or(|f| *f == key) {
                        keys.insert(key);
                    }
                }
            }
        }
        keys.into_iter().collect()
    }
    pub fn bound_key(&self, id: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|k| self.sessions.flight(k).is_some_and(|f| f.id() == id))
            .map(String::as_str)
    }
    pub fn next_due_at(&self) -> Option<i64> {
        self.next
    }
    pub fn advance_clock(&mut self, now: i64, db: Option<&Connection>) -> Option<String> {
        // Consume the old deadline before doing work. A failed timer cannot
        // keep waking the process on the same stale timestamp.
        self.next.take()?;
        self.now = self.now.max(now);
        let mut out = Output {
            timer: true,
            ..Default::default()
        };
        if self.pump(db, &mut out).is_err() {
            return Some(r#"{"event":"timer","ok":false,"error":"processing_failed"}"#.into());
        }
        self.next = out.next;
        (!out.effects.is_empty()).then(|| out.render(self.now))
    }
    fn call(&mut self, input: Value, db: Option<&Connection>) -> Result<Reply> {
        let meta=matches!(input["op"].as_str(),Some("toolCall"|"prepare")).then(||json!({"op":input["op"],"now":self.now,"key":input["key"],"tool":{"name":input["tool"]["name"]},"recordUsage":input["recordUsage"]}));
        let reply = self
            .sessions
            .exchange(input, db, true)
            .map_err(|_| "processing_failed")?;
        if let Some(meta) = meta {
            self.activity.record(&meta, &reply.value);
        }
        Ok(reply)
    }
    fn request(&self, key: &str, op: &str) -> Value {
        let mut v = input::request(&self.config, key, op, self.now);
        self.settings.inject(&mut v);
        self.access.apply(key, &mut v);
        if op == "console" {
            if let Some(choice) = self.models.selection(key) {
                v["model"] = choice["model"].clone();
            }
        }
        if op != "console" && v["roleState"]["mode"] == "silent" {
            v["canSendMessage"] = false.into();
        }
        v
    }
    // Recheck read-only visibility on asynchronous returns without logging
    // a second tool call, committing a session or advancing the scheduler.
    pub fn recheck_media(&self, request: &Value, now: i64) -> Option<Value> {
        let id = request["turnId"].as_str()?;
        let key = self.bound_key(id)?;
        let mut v = self.request(key, "toolCall");
        v.as_object_mut()?
            .retain(|k, _| crate::tool_bridge::host_field(k));
        v["turnId"] = id.into();
        v["now"] = now.into();
        v["tool"] = request["tool"].clone();
        self.sessions
            .recheck_media(crate::tool_bridge::project(&v).ok()?, key, now)
    }
    pub fn model_permissions(&self, key: &str) -> Value {
        let Some(f) = self.sessions.flight(key) else {
            return json!({});
        };
        let mut v = self.request(key, "toolCall");
        if !crate::session_policy::apply(&mut v, &mut None) {
            return json!({});
        }
        v.as_object_mut()
            .unwrap()
            .retain(|flag, grant| flag.starts_with("can") && *grant == true && f.granted(flag));
        v
    }
    fn allowed(&self, key: &str) -> bool {
        let mut req = self.request(key, "console");
        crate::session_policy::apply(&mut req, &mut None)
    }
    fn runnable(&self, key: &str) -> bool {
        let mut req = self.request(key, "tick");
        crate::session_policy::apply(&mut req, &mut None) && !crate::incoming::paused(&req)
    }
    fn handle(&mut self, mut v: Value, db: Option<&Connection>) -> Result<Output> {
        let (op, now) = input::validate(&v)?;
        if now < self.now {
            return Err("clock_reversed");
        }
        if op != "init" && self.config.is_null() {
            return Err("not_initialized");
        }
        let op = op.to_owned();
        let mut out = Output::default();
        self.now = now;
        match op.as_str() {
            "init" | "configure" => {
                if op == "init" && !self.config.is_null() {
                    return Err("already_initialized");
                }
                let limit = input::config(&v["config"])?;
                if db.is_none() && !self.sessions.persistent_enabled() {
                    if v["config"]["recordUsage"] == true
                        || v["config"]["contextRequest"]["recallFacts"] == true
                        || v["config"]["contextRequest"]["recallProfiles"] == true
                    {
                        return Err("history_disabled");
                    }
                    v["config"]["permissions"]["canReadSharedMemory"] = false.into();
                }
                let settings =
                    crate::console::Settings::open(&v["config"], self.sessions.persistent_db())?;
                if op == "init" {
                    self.persisted = self
                        .sessions
                        .persisted_keys()
                        .map_err(|_| "history_failed")?;
                }
                v["config"]["contextGuard"] =
                    crate::console::guard_config(&v["config"]["contextGuard"]);
                if v["config"]["send"]["contentGuard"] != false {
                    self.sessions.require_content_guard();
                }
                let access = access::Access::open(&v["config"], self.sessions.persistent_db())?;
                self.models = models::Models::open(&v["config"], self.sessions.persistent_db())?;
                self.access = access;
                self.settings = settings;
                self.limit = self.settings.limit().unwrap_or(limit);
                self.config = v["config"].take();
                self.due.clear();
                out.result = json!({"maxConcurrentTurns":self.limit}).to_string();
            }
            "tick" => (),
            "message" | "notice" => {
                let key = input::event_key(&v["event"])?;
                let mut req =
                    self.request(&key, if op == "message" { "enqueue" } else { "notice" });
                req["event"] = v["event"].take();
                req["normalizeEvent"] = true.into();
                if op == "message" && self.operator_message(&req, &key, db, &mut out)? {
                    self.pump(db, &mut out)?;
                    return Ok(out);
                }
                req["_hostEnqueue"] = (op == "message").into();
                let previous = self.sessions.flight(&key).map(|f| f.id().to_owned());
                let r = self.call(req, db)?;
                self.access.record(&key, &r.value["dispatch"]);
                if let Some(id) = previous.filter(|_| self.sessions.flight(&key).is_none()) {
                    out.effect(json!({"type":"cancelled","key":key,"turnId":id}), &r);
                }
                if r.value.get("error").is_none() {
                    self.due.remove(&key);
                    if !self.keys.contains(&key) {
                        self.keys.push_back(key.clone());
                    }
                }
                if r.value["dispatch"]["action"] == "repeat" {
                    self.immediate(&key, "repeat", &r.value["dispatch"], &mut out)?;
                } else if r.value["action"] == "template" {
                    self.immediate(&key, "template", &r.value, &mut out)?;
                } else {
                    out.result = r.encoded;
                }
            }
            "console" => {
                let read = v["request"]["method"] == "GET";
                out.result = self.console(v, db, &mut out)?;
                if read {
                    out.next = self.next;
                    return Ok(out);
                }
            }
            _ => self.external(&op, v, db, &mut out)?,
        }
        self.pump(db, &mut out)?;
        Ok(out)
    }
    fn external(
        &mut self,
        op: &str,
        mut v: Value,
        db: Option<&Connection>,
        out: &mut Output,
    ) -> Result<()> {
        let id = v["turnId"].as_str().ok_or("invalid_turn")?.to_owned();
        if op == "confirm" && id.starts_with("local-") {
            return self.confirm_immediate(&id, &v, db, out);
        }
        let key = self
            .keys
            .iter()
            .find(|k| self.sessions.flight(k).is_some_and(|f| f.id() == id))
            .cloned()
            .ok_or("invalid_turn")?;
        let mut req = self.request(&key, op);
        req["turnId"] = id.clone().into();
        match op {
            "toolCall" => {
                req.as_object_mut()
                    .unwrap()
                    .retain(|k, _| crate::tool_bridge::host_field(k));
                req["tool"] = v["tool"].take();
            }
            "complete" | "cliStream" => {
                if self.sessions.flight(&key).is_some_and(|f| f.waiting()) && op == "complete" {
                    return Err("wait_pending");
                }
                req["turn"] = v["turn"].take();
            }
            "confirm" | "confirmSend" => {
                for name in [
                    "sent",
                    "sentMessages",
                    "deliveryUnknown",
                    "sentMessageIds",
                    "sendId",
                    "affectionEval",
                ] {
                    if let Some(val) = v.get_mut(name) {
                        req[name] = val.take();
                    }
                }
            }
            "fail" => {
                let ms = match v["kind"].as_str() {
                    Some("failed") => 0,
                    Some("rateLimited" | "rate_limit") => self.config["rateLimitCooldownMs"]
                        .as_i64()
                        .unwrap_or(45000)
                        .max(1000),
                    Some("upstream" | "fatal_auth") => self.config["fatalAuthCooldownMs"]
                        .as_i64()
                        .unwrap_or(180000)
                        .max(5000),
                    _ => return Err("invalid_failure"),
                };
                if self
                    .sessions
                    .flight(&key)
                    .is_some_and(|f| f.awaiting_confirmation() || f.expired(self.now))
                {
                    return Err("invalid_stage");
                }
                self.cooldown = self.cooldown.max(self.now.saturating_add(ms));
                req["op"] = "cancel".into();
            }
            "cancel" => (),
            _ => return Err("invalid_operation"),
        }
        let mut r = self.call(req, db)?;
        if self.sessions.flight(&key).is_none() {
            if matches!(op, "cancel" | "fail") {
                self.prepared.remove(&key);
            }
            self.due.remove(&key);
            self.keys.retain(|k| k != &key);
            self.keys.push_back(key.clone());
        } else if let Some(rem) = r.value["remainingMs"].as_i64() {
            self.due
                .insert(key.clone(), Some(self.now.saturating_add(rem.max(1))));
        }
        out.pending = r.value["pending"] == true;
        if r.value["status"] == "awaiting_confirmation" {
            out.effect(
                json!({"type":"send","key":key,"turnId":id,"plan":r.value["turn"]["sendPlan"]}),
                &r,
            );
        } else if op == "toolCall" && r.value["plan"]["sendId"].is_string() {
            out.effect(
                json!({"type":"toolSend","key":key,"turnId":id,"plan":r.value["plan"]}),
                &r,
            );
        }
        if op == "toolCall" {
            if r.value["image"]["data"].is_string() {
                let data = r.value["image"]
                    .as_object_mut()
                    .unwrap()
                    .remove("data")
                    .unwrap();
                r.value["image"]["base64Length"] = data.as_str().unwrap().len().into();
                r.encoded = r.value.to_string();
                r.value["image"]["data"] = data;
                out.tool_data = Some(r.value);
                out.result = r.encoded;
                return Ok(());
            }
            if r.value.get("readPlan").is_some()
                || r.value["info"]["messageId"].is_number()
                || r.value["info"]["messageId"].is_string()
            {
                out.tool_data = Some(r.value.clone());
            }
        }
        if r.value["plan"]["sticker"].is_object() {
            r.value["plan"].as_object_mut().unwrap().remove("wire");
            r.encoded = r.value.to_string();
        }
        out.result = r.encoded;
        Ok(())
    }
    fn pump(&mut self, db: Option<&Connection>, out: &mut Output) -> Result<()> {
        self.commands.expire(self.now, out);
        let mut running = 0usize;
        // Release leases first so a later key in the rotation cannot hold a
        // stale slot while a different key is already due.
        for key in self.keys.clone() {
            let Some(f) = self.sessions.flight(&key) else {
                continue;
            };
            let id = f.id().to_owned();
            let allowed = self.runnable(&key);
            if f.expired(self.now) || (!allowed && !f.awaiting_confirmation()) {
                let mut req = self.request(&key, "cancel");
                req["turnId"] = id.clone().into();
                let r = self.call(req, db)?;
                if self.sessions.flight(&key).is_none() {
                    self.due.remove(&key);
                    self.prepared.remove(&key);
                    out.effect(json!({"type":"cancelled","key":key,"turnId":id}), &r);
                    continue;
                }
            }
            let f = self.sessions.flight(&key).unwrap();
            running += 1;
            out.due(f.deadline());
            if f.waiting() && allowed {
                if let Some(Some(at)) = self
                    .due
                    .get(&key)
                    .filter(|v| v.is_some_and(|n| n > self.now))
                {
                    out.due(*at);
                    continue;
                }
                let mut req = self.request(&key, "waitForMessages");
                req["turnId"] = id.clone().into();
                req["phase"] = "poll".into();
                let r = self.call(req, db)?;
                if let Some(rem) = r.value["remainingMs"].as_i64() {
                    let at = self.now.saturating_add(rem.max(1));
                    self.due.insert(key.clone(), Some(at));
                    out.due(at);
                } else {
                    self.sessions.end_wait(&key);
                    out.effect(
                        json!({"type":"toolResult","key":key,"turnId":id,"result":r.value}),
                        &r,
                    );
                }
            }
        }
        if self.cooldown > self.now {
            out.due(self.cooldown);
        }
        // Move only dispatched keys to the tail. A hot first key cannot take
        // the next freed slot from a ready peer.
        for key in self.keys.clone() {
            if self.sessions.flight(&key).is_some() || self.commands.busy(&key) {
                continue;
            }
            if let Some(cached) = self.due.get(&key) {
                match cached {
                    None => continue,
                    Some(at) if *at > self.now => {
                        out.due(*at);
                        continue;
                    }
                    _ => (),
                }
            }
            if !self.runnable(&key) {
                self.due.insert(key, None);
                continue;
            }
            if !self.sessions.ready(&key) {
                let tick = self.call(self.request(&key, "tick"), db)?;
                if tick.value["dispatch"]["action"] != "ready" {
                    let next = tick.value["nextDueAt"].as_i64();
                    self.due.insert(key.clone(), next);
                    if let Some(at) = next {
                        out.due(at);
                    }
                    continue;
                }
            }
            if self.now < self.cooldown || self.limit > 0 && running >= self.limit {
                continue;
            }
            self.due.remove(&key);
            let mut prepare = self.request(&key, "prepare");
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut signature = DefaultHasher::new();
            self.models
                .selection(&key)
                .map(Value::to_string)
                .hash(&mut signature);
            for field in [
                &prepare["sessionRole"],
                &prepare["contextRequest"]["roleCard"],
                &prepare["contextRequest"]["initialPrompt"],
            ] {
                field.to_string().hash(&mut signature);
            }
            let version = signature.finish();
            if self.prepared.get(&key) != Some(&version) {
                prepare["_newContext"] = true.into();
            }
            let r = self.call(prepare, db)?;
            if r.value["status"] != "prepared" {
                if r.value.get("error").is_some() {
                    out.effect(
                        json!({"type":"error","key":key,"error":r.value["error"]}),
                        &r,
                    );
                }
                continue;
            }
            self.prepared.insert(key.clone(), version);
            running += 1;
            if let Some(end) = r.value["expiresAt"].as_i64() {
                out.due(end);
            }
            let mut effect = json!({"type":"model","key":key,"turnId":r.value["turnId"],"expiresAt":r.value["expiresAt"],"reason":r.value["turn"]["reason"],"text":r.value["turn"]["text"]});
            if let Some(choice) = self.models.selection(&key) {
                effect["model"] = choice["model"].clone();
                effect["effort"] = choice["reasoningEffort"].clone();
            }
            out.effect(effect, &r);
            self.keys.retain(|k| k != &key);
            self.keys.push_back(key);
        }
        Ok(())
    }
}
