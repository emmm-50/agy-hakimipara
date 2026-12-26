//! Offline owner of the trusted envelope and fair session dispatch. No real
//! transport, background timer, credential, or CLI process is involved.
mod access;
mod care;
mod commands;
mod console_api;
mod feedback;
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
    // Internal cache invalidation only, never serialized in a client result.
    pub retired: Vec<String>,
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
    instructions: HashMap<String, Value>,
    feedback: feedback::Feedback,
    prepared: HashMap<String, u64>,
    model_source: Option<String>,
    settings: crate::console::Settings,
    activity: crate::console::Activity,
    config: Value,
    alarm: Option<i64>,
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
            instructions: Default::default(),
            feedback: Default::default(),
            prepared: Default::default(),
            model_source: None,
            models: Default::default(),
            settings: Default::default(),
            activity: Default::default(),
            config: Value::Null,
            alarm: None,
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
        let out = self.handle(value, db, false)?;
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
        if v["policy"]["separateToolFlags"] == true {
            if op == "console" && v["canUseConsole"] == true {
                for (tool, flags) in [
                    ("socialState", &["canReadStatus"][..]),
                    ("searchHistory", &["canReadHistory"][..]),
                    ("setWakeConfig", &["canSetWakeConfig"][..]),
                    (
                        "memory",
                        &[
                            "canReadProfiles",
                            "canWriteProfiles",
                            "canReadMemory",
                            "canAppendMemory",
                            "canUpdateMemory",
                            "canRemoveMemory",
                            "canMaintainFacts",
                            "canRecallProfiles",
                            "canRecallFacts",
                        ][..],
                    ),
                ] {
                    if let Some(tools) = v["policy"]["tools"].as_object_mut() {
                        tools.remove(tool);
                    }
                    for flag in flags {
                        v[*flag] = true.into();
                    }
                }
            }
        }
        if matches!(op, "prepare" | "toolCall") {
            v["sharedPublicApproved"] = (self.config["sharedPublicApproved"] == true).into();
            if v["policy"]["sharedMemory"]["enabled"] == false {
                v["canReadSharedMemory"] = false.into();
                v["canWriteSharedMemory"] = false.into();
            }
            if !crate::ledger::owner(&v)
                && (v["policy"]["sharedMemory"]["allowCatWritePublic"] != true
                    || v["sharedPublicApproved"] != true)
            {
                v["canWriteSharedMemory"] = false.into();
            }
        }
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
        v["canReply"] = (v["canReply"] == true).into();
        v["canAliasGroup"] = key.starts_with("group:").into();
        v["canAliasPrivate"] = key.starts_with("private:").into();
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
    /// Reuse the normal send budget, quote validation and read cursor, but
    /// report the named media tool only once when the platform responds.
    pub fn reserve_media(
        &mut self,
        id: &str,
        args: Value,
        now: i64,
        db: Option<&Connection>,
    ) -> Result<Output> {
        let request = json!({"op":"toolCall","turnId":id,"now":now,"tool":{"name":"qq_send_message","arguments":args}});
        let out = self.handle(request, db, true)?;
        self.next = out.next;
        Ok(out)
    }
    fn handle(
        &mut self,
        mut v: Value,
        db: Option<&Connection>,
        media_reservation: bool,
    ) -> Result<Output> {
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
                    if let Some(db) = self.sessions.persistent_db() {
                        self.feedback =
                            feedback::Feedback::load(db).map_err(|_| "feedback_store_failed")?;
                    }
                    self.persisted = self
                        .sessions
                        .persisted_keys()
                        .map_err(|_| "history_failed")?;
                }
                v["config"]["contextGuard"] =
                    crate::console::guard_config(&v["config"]["contextGuard"]);
                if v["config"]["persistConsoleSettings"] == true {
                    use rusqlite::OptionalExtension;
                    let db = self
                        .sessions
                        .persistent_db()
                        .ok_or("persistent_sessions_required")?;
                    db.execute_batch("CREATE TABLE IF NOT EXISTS console_guard_v1(id INTEGER PRIMARY KEY CHECK(id=1),config TEXT NOT NULL)").map_err(|_|"settings_store_failed")?;
                    if v["config"]["permissions"]["canManageContextGuard"] == true
                        && v["config"]["policy"]["canManageContextGuard"] != false
                    {
                        if let Some(raw) = db
                            .query_row("SELECT config FROM console_guard_v1 WHERE id=1", [], |r| {
                                r.get::<_, String>(0)
                            })
                            .optional()
                            .map_err(|_| "settings_store_failed")?
                        {
                            v["config"]["contextGuard"] = crate::console::guard_config(
                                &serde_json::from_str(&raw).map_err(|_| "settings_store_failed")?,
                            );
                        }
                    }
                }
                if v["config"]["send"]["contentGuard"] != false {
                    self.sessions.require_content_guard();
                }
                let access = access::Access::open(&v["config"], self.sessions.persistent_db())?;
                self.models = models::Models::open(&v["config"], self.sessions.persistent_db())?;
                self.access = access;
                self.settings = settings;
                self.limit = self.settings.limit().unwrap_or(limit);
                if let Some(store) = self.sessions.persistent_db().or(db) {
                    crate::lexicon::seed(store, &v["config"])
                        .map_err(|_| "lexicon_store_failed")?;
                }
                self.config = v["config"].take();
                self.alarm = None;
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
                if r.value["stored"] == true
                    && key.starts_with("group:")
                    && self.config["permissions"]["canManageSlang"] == true
                {
                    if let Some(store) = self.sessions.persistent_db().or(db) {
                        let mut input = self.request(&key, "prepare");
                        if crate::session_policy::apply(&mut input, &mut None)
                            && crate::lexicon::auto_extract(store, &input).is_err()
                        {
                            out.simple(
                                json!({"type":"error","key":key,"error":"slang_extract_failed"}),
                            );
                        }
                    }
                }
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
                if !read {
                    self.alarm = None;
                }
                if read {
                    out.next = self.next;
                    return Ok(out);
                }
            }
            _ => self.external(&op, v, db, &mut out, media_reservation)?,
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
        media_reservation: bool,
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
                if matches!(
                    v["tool"]["name"].as_str(),
                    Some("qq_slang_query" | "qq_slang_submit")
                ) {
                    out.result = self.slang_tool(&key, &v, db)?.to_string();
                    return Ok(());
                }
                req.as_object_mut()
                    .unwrap()
                    .retain(|k, _| crate::tool_bridge::host_field(k));
                req["tool"] = v["tool"].take();
                if matches!(
                    req["tool"]["name"].as_str(),
                    Some(
                        "qq_report_feedback"
                            | "qq_reminder_add"
                            | "qq_reminder_remove"
                            | "qq_reminder_list"
                    )
                ) {
                    let mut data =
                        crate::tool_bridge::project(&req).map_err(|_| "invalid_tool_arguments")?;
                    let result = if data["op"] == "reportFeedback" {
                        self.feedback(&data, true)
                            .unwrap_or_else(|error| json!({"ok":false,"error":error}))
                    } else if crate::session_policy::apply(&mut data, &mut None)
                        && self
                            .sessions
                            .flight(&key)
                            .is_some_and(|f| f.allows(&data, "canUseReminders", self.now))
                    {
                        self.alarm = None;
                        crate::reminders::run(
                            &data,
                            self.sessions
                                .persistent_db()
                                .or(db)
                                .ok_or("history_disabled")?,
                        )
                        .map_err(|_| "history_failed")?
                    } else {
                        json!({"ok":false,"error":"tool_denied"})
                    };
                    self.activity.record(&req, &result);
                    out.result = result.to_string();
                    return Ok(());
                }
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
        let mut r = if media_reservation {
            self.sessions
                .exchange(req, db, true)
                .map_err(|_| "processing_failed")?
        } else {
            self.call(req, db)?
        };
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
    fn allow_instruction(&self, key: &str, reason: &str) -> bool {
        let req = self.request(key, "prepare");
        if !self.runnable(key) || req["roleState"]["mode"] == "silent" {
            return false;
        }
        let allowed = |flag: &str| req[flag] == true && req["policy"][flag] != false;
        match reason {
            "inject" => allowed("canInjectTurn") && allowed("canUseConsole"),
            "reminder" => {
                allowed("canUseReminders")
                    && allowed("canWake")
                    && allowed("canSendMessage")
                    && req["policy"]["tools"]["reminders"] != false
                    && req["policy"]["socialV2"]["tools"]["reminders"] != false
            }
            _ => false,
        }
    }
    fn queue_instruction(&mut self, key: &str, reason: &str, text: &str) -> Result<Value> {
        if key.is_empty() || !self.allow_instruction(key, reason) {
            return Err("console_denied");
        }
        let text = crate::js::js_trim(text);
        if text.is_empty() || text.encode_utf16().count() > 4000 {
            return Err("invalid_instruction");
        }
        if crate::content_guard::sensitive(text) {
            return Err("content_blocked");
        }
        if self.instructions.contains_key(key) || self.instructions.len() >= 128 {
            return Err("session_busy");
        }
        self.instructions.insert(
            key.into(),
            json!({"reason":reason,"text":text,"expires":self.now.saturating_add(300000)}),
        );
        self.due.remove(key);
        if !self.keys.iter().any(|k| k == key) {
            self.keys.push_back(key.into())
        }
        Ok(json!({"ok":true,"key":key,"queued":true}))
    }
    fn alarms(&mut self, db: Option<&Connection>, out: &mut Output) -> Result<()> {
        if self.config["permissions"]["canUseReminders"] != true
            || self.config["permissions"]["canWake"] != true
        {
            return Ok(());
        }
        let Some(db) = self.sessions.persistent_db().or(db) else {
            return Ok(());
        };
        if let Some(at) = self.alarm.filter(|at| *at > self.now) {
            if at != i64::MAX {
                out.due(at);
            }
            return Ok(());
        }
        let mut due = vec![];
        let mut next = i64::MAX;
        for key in crate::reminders::scopes(db).map_err(|_| "history_failed")? {
            if !self.allow_instruction(&key, "reminder") {
                continue;
            }
            let when =
                crate::reminders::next_due(db, &key, self.now).map_err(|_| "history_failed")?;
            let Some(at) = when else { continue };
            if at > self.now {
                next = next.min(at);
                continue;
            }
            if !self.instructions.contains_key(&key) && self.instructions.len() + due.len() < 128 {
                if let Some(v) =
                    crate::reminders::take_due(db, &key, self.now).map_err(|_| "history_failed")?
                {
                    due.push((key.clone(), v));
                }
                if let Some(at) =
                    crate::reminders::next_due(db, &key, self.now).map_err(|_| "history_failed")?
                {
                    next = next.min(at.max(self.now + 1));
                }
            }
        }
        self.alarm = Some(next);
        if next != i64::MAX {
            out.due(next);
        }
        for (key, row) in due {
            self.queue_instruction(
                &key,
                "reminder",
                row["text"].as_str().ok_or("invalid_reminder")?,
            )?;
        }
        Ok(())
    }
    fn pump(&mut self, db: Option<&Connection>, out: &mut Output) -> Result<()> {
        self.commands.expire(self.now, out);
        self.alarms(db, out)?;
        for key in self.instructions.keys().cloned().collect::<Vec<_>>() {
            let job = &self.instructions[&key];
            let until = job["expires"].as_i64().unwrap_or(0);
            if until <= self.now
                || !self.allow_instruction(&key, job["reason"].as_str().unwrap_or_default())
            {
                self.instructions.remove(&key);
            } else {
                out.due(until);
            }
        }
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
            let instruction = self.instructions.contains_key(&key);
            if let Some(cached) = self.due.get(&key).filter(|_| !instruction) {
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
            if !instruction && !self.sessions.ready(&key) {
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
            if let Some(store) = self.sessions.persistent_db().or(db) {
                crate::lexicon::inject(store, &mut prepare).map_err(|_| "lexicon_store_failed")?;
            }
            if let Some(job) = self.instructions.remove(&key) {
                self.alarm = None;
                out.due(self.now + 1);
                prepare["_instruction"] = job;
            }
            let version = self.context_version(&key, &prepare);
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

impl Host {
    fn context_version(&self, key: &str, prepare: &Value) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut signature = DefaultHasher::new();
        self.model_source.hash(&mut signature);
        self.config["policy"]["selfUserId"]
            .as_str()
            .hash(&mut signature);
        self.config["agentPreset"].as_str().hash(&mut signature);
        self.models
            .selection(key)
            .map(Value::to_string)
            .hash(&mut signature);
        for field in [
            &prepare["sessionRole"],
            &prepare["contextRequest"]["roleCard"],
            &prepare["contextRequest"]["initialPrompt"],
        ] {
            field.to_string().hash(&mut signature);
        }
        signature.finish()
    }
    /// Private model bindings are never part of the session projection, MCP
    /// arguments, migration format or console. The CLI runner owns this API.
    pub fn restore_model_contexts(&mut self, source: String) -> Result<HashMap<String, String>> {
        let db = self
            .sessions
            .persistent_db()
            .ok_or("persistent_sessions_required")?;
        let mut stmt=db.prepare("SELECT r.scope,r.signature,r.conversation FROM model_resume_v1 r JOIN session_state_v1 s ON s.scope=r.scope").map_err(|_|"model_context_store_failed")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|_| "model_context_store_failed")?;
        let mut contexts = HashMap::new();
        self.model_source = Some(source);
        for row in rows {
            let (key, version, conv) = row.map_err(|_| "model_context_store_failed")?;
            if crate::sessions::canonical(&key).as_deref() != Some(&key) || !self.allowed(&key) {
                continue;
            }
            if !valid_conversation_id(&conv)
                || version as u64 != self.context_version(&key, &self.request(&key, "prepare"))
            {
                continue;
            }
            self.prepared.insert(key.clone(), version as u64);
            contexts.insert(key, conv);
        }
        Ok(contexts)
    }
    pub fn remember_model_context(&self, key: &str, conversation: &str) -> Result<()> {
        if self.model_source.is_none()
            || !self.allowed(key)
            || !valid_conversation_id(conversation)
            || self.sessions.flight(key).is_some()
        {
            return Ok(());
        }
        let Some(version) = self.prepared.get(key) else {
            return Ok(());
        };
        self.sessions
            .persistent_db()
            .ok_or("persistent_sessions_required")?
            .execute(
                "INSERT OR REPLACE INTO model_resume_v1 VALUES(?,?,?)",
                rusqlite::params![key, *version as i64, conversation],
            )
            .map_err(|_| "model_context_store_failed")?;
        Ok(())
    }
    pub fn active(&self) -> bool {
        self.commands.active() || self.keys.iter().any(|k| self.sessions.flight(k).is_some())
    }
    pub fn image_limit(&self) -> usize {
        self.access
            .image_limit(&self.config["policy"]["botPermissions"])
    }
    pub fn record_service(&mut self, key: &str, tool: &str, now: i64, ok: bool) {
        self.activity.service(key, tool, now, ok)
    }
    /// The service transport has no session selector of its own.
    pub fn service_grant(&self, id: &str, flag: &str, now: i64) -> Option<&str> {
        let key = self.bound_key(id)?;
        let f = self.sessions.flight(key)?;
        if !self.runnable(key)
            || f.waiting()
            || !f.allows(&json!({"turnId":id}), flag, now)
            || self.model_permissions(key)[flag] != true
        {
            return None;
        }
        Some(key)
    }
    pub fn service_console(&self, flag: &str, key: &str, send: bool) -> bool {
        let mut v = self.request(key, "console");
        v["canUseConsole"] == true
            && v["policy"]["canUseConsole"] != false
            && v[flag] == true
            && v["policy"][flag] != false
            && (key.is_empty()
                || crate::sessions::canonical(key).as_deref() == Some(key)
                    && crate::session_policy::apply(&mut v, &mut None)
                    && (!send || v["canSendMessage"] == true && !crate::incoming::paused(&v)))
    }
    pub fn service_send(
        &mut self,
        key: &str,
        source: &str,
        text: &str,
        now: i64,
    ) -> Result<Output> {
        if now < self.now
            || !self.runnable(key)
            || crate::sessions::canonical(key).as_deref() != Some(key)
        {
            return Err("session_denied");
        }
        self.now = now;
        let mut out = Output::default();
        self.immediate(key, source, &json!({"text":text}), &mut out)?;
        if out.effects.is_empty() {
            return Err("send_denied");
        }
        self.next = Some(self.next.unwrap_or(i64::MAX).min(now + 60000));
        Ok(out)
    }
}

pub fn valid_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && !matches!(id, "." | "..")
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
