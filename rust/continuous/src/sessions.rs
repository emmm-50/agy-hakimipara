//! Process-local state for the explicit JSONL sessions mode.
use crate::js::{js_to_string, js_trim};
pub(crate) use crate::wake_config::initial;
use crate::PreviewCuts;
use crate::{session_store, wake_config};
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub struct Sessions {
    owner: Option<(rusqlite::Connection, std::fs::File)>,
    policies: HashMap<String, Value>,
    active: HashMap<String, crate::staged::Flight>,
    states: HashMap<String, Saved>,
    seen: VecDeque<String>,
}

pub(crate) fn canonical(raw: &str) -> Option<String> {
    let (kind, digits) = js_trim(raw).split_once(':')?;
    if !matches!(kind, "group" | "private") || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = digits.parse::<u64>().ok()?;
    (n > 0 && n <= MAX_SAFE_INTEGER as u64).then(|| format!("{kind}:{n}"))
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
        || [
            "groupEntries",
            "allowedGroupIds",
            "sharedEntries",
            "sharedMemory",
            "sharedConfig",
        ]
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

    fn restore(
        &self,
        input: &mut Value,
        active: Option<&crate::staged::Flight>,
    ) -> Vec<(char, u16)> {
        // Keep the committed state intact until processing and encoding succeed.
        input["st"] = self.state.clone();
        let mut cuts = PreviewCuts::new(input);
        if !self.tails.is_empty() {
            if let Some(flight) = active {
                flight.reserve(&mut cuts);
            }
        }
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

// Preserve typed decisions and request-local UTF-16 cuts for host projection.
// The sessions CLI emits exactly the JSON validated before committing the row.
pub(crate) struct Reply {
    pub value: Value,
    pub escapes: Vec<(char, u16)>,
    pub encoded: String,
}
impl Reply {
    pub fn new(value: Value, escapes: Vec<(char, u16)>) -> serde_json::Result<Self> {
        let encoded = crate::encode(&value, escapes.clone())?;
        Ok(Self {
            value,
            escapes,
            encoded,
        })
    }
}
fn reject(code: &str) -> serde_json::Result<Reply> {
    Reply::new(json!({"error":code}), vec![])
}

impl Sessions {
    // Keep the lock for the lifetime of this in-memory owner. SQLite alone
    // serializes writers but cannot invalidate another process's stale state.
    pub fn persistent(db: rusqlite::Connection) -> Result<Self, Box<dyn std::error::Error>> {
        let lock = std::fs::File::open(db.path().ok_or("missing database path")?)?;
        lock.try_lock()?;
        session_store::init(&db)?;
        Ok(Self {
            owner: Some((db, lock)),
            ..Self::default()
        })
    }
    pub fn process(
        &mut self,
        input: Value,
        db: Option<&rusqlite::Connection>,
    ) -> serde_json::Result<String> {
        self.exchange(input, db, false).map(|r| r.encoded)
    }
    pub(crate) fn memory_groups(
        &self,
        db: Option<&rusqlite::Connection>,
    ) -> rusqlite::Result<Vec<String>> {
        let Some(db) = self.owner.as_ref().map(|(db, _)| db).or(db) else {
            return Ok(vec![]);
        };
        let mut sql=String::from("SELECT DISTINCT scope FROM raw_events WHERE scope LIKE 'group:%' UNION SELECT 'group:' || group_id FROM member_profiles WHERE group_id!='private'");
        if db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='session_facts_v1')",[],|r|r.get::<_,bool>(0))? {
            sql.push_str(" UNION SELECT scope FROM session_facts_v1 WHERE scope LIKE 'group:%'");
        }
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.filter(|r| {
            r.as_ref()
                .map_or(true, |k| canonical(k).as_ref() == Some(k))
        })
        .collect()
    }
    pub(crate) fn persisted_keys(&self) -> rusqlite::Result<Vec<String>> {
        let Some((db, _)) = &self.owner else {
            return Ok(Vec::new());
        };
        let mut stmt = db.prepare("SELECT scope FROM session_state_v1 ORDER BY scope")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.filter(|r| {
            r.as_ref()
                .map_or(true, |k| canonical(k).as_ref() == Some(k))
        })
        .collect()
    }
    pub(crate) fn persistent_db(&self) -> Option<&rusqlite::Connection> {
        self.owner.as_ref().map(|(db, _)| db)
    }
    pub(crate) fn recheck_media(&self, mut input: Value, key: &str, now: i64) -> Option<Value> {
        let mut f = self.active.get(key)?.clone();
        if f.expired(now)
            || f.awaiting_confirmation()
            || input["turnId"] != f.id()
            || !matches!(
                input["op"].as_str(),
                Some("getVideo" | "getAudio" | "getImages" | "getForwardMsg" | "getMessageDetail")
            )
            || !crate::session_policy::apply(&mut input, &mut None)
            || crate::incoming::paused(&input)
        {
            return None;
        }
        self.states.get(key)?.restore(&mut input, Some(&f));
        let (mut value, _) = crate::staged::read_media(input, &mut f)?;
        value.as_object_mut()?.remove("st");
        value["key"] = key.into();
        Some(value)
    }
    pub(crate) fn sync_wake(
        &mut self,
        keys: &[String],
        wake: &Value,
        force: bool,
        now: i64,
    ) -> rusqlite::Result<usize> {
        let mut updates = vec![];
        let db = self.owner.as_ref().map(|(db, _)| db);
        let tx = db.map(|db| db.unchecked_transaction()).transpose()?;
        let mut count = 0;
        for key in keys {
            let cold;
            let (st, tails) = if let Some(v) = self.states.get(key) {
                (&v.state, &v.tails)
            } else if let Some(db) = db {
                cold = session_store::load(db, key, now)?;
                let Some((st, tails)) = &cold else { continue };
                (st, tails)
            } else {
                continue;
            };
            let mut next = st.clone();
            if force {
                next["wakeConfig"]["confirmedBy"] = "default".into();
            }
            if wake_config::refresh(&mut next, wake) {
                count += 1;
                if let Some(db) = db {
                    session_store::save(db, key, &next, tails, self.active.get(key))?;
                }
                updates.push((key, next["wakeConfig"].take()));
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        for (key, wake) in updates {
            if let Some(v) = self.states.get_mut(key) {
                v.state["wakeConfig"] = wake;
            }
        }
        for key in keys {
            if let Some(v) = self.states.get_mut(key) {
                v.state["proactiveTimer"] = Value::Null;
            }
        }
        Ok(count)
    }
    pub(crate) fn seen_in(&self, key: &str, mid: &str) -> bool {
        self.seen.contains(&format!("{key}:{mid}"))
            || self.states.get(key).is_some_and(|saved| {
                saved.state["recentMessages"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|m| js_to_string(&m["messageId"]) == mid))
            })
    }
    pub(crate) fn send_budget(
        &self,
        key: &str,
        now: i64,
        input: &mut Value,
    ) -> rusqlite::Result<bool> {
        let saved;
        let state = if let Some(v) = self.states.get(key) {
            &v.state
        } else if let Some(db) = self.persistent_db() {
            saved = session_store::load(db, key, now)?
                .map(|v| v.0)
                .unwrap_or_default();
            &saved
        } else {
            &Value::Null
        };
        input["st"] = json!({"sendTimes":state["sendTimes"]});
        Ok(state["notInGroup"] == true
            || state["mutedUntil"]
                .as_f64()
                .is_some_and(|until| until > now as f64))
    }
    pub(crate) fn clear_schedules(&mut self, keys: &[String]) {
        for key in keys {
            if let Some(saved) = self.states.get_mut(key) {
                for name in [
                    "pendingWakeTimer",
                    "readyWake",
                    "sleepTimer",
                    "proactiveTimer",
                    "rateLimitRetryTimer",
                    "replyCheckTimer",
                    "pendingWakeReasons",
                ] {
                    saved.state.as_object_mut().unwrap().remove(name);
                }
            }
        }
    }
    pub(crate) fn reset_scopes(&mut self, keys: &[String]) -> rusqlite::Result<()> {
        if let Some(db) = self.persistent_db() {
            let tx = db.unchecked_transaction()?;
            for key in keys {
                crate::session_store::remove(&tx, key)?;
            }
            tx.commit()?;
        }
        for key in keys {
            self.states.remove(key);
            self.active.remove(key);
            self.policies.remove(key);
        }
        self.seen.retain(|item| {
            item.rsplit_once(':')
                .is_none_or(|(k, _)| !keys.iter().any(|key| key == k))
        });
        Ok(())
    }
    pub(crate) fn persistent_enabled(&self) -> bool {
        self.owner.is_some()
    }
    pub(crate) fn flight(&self, key: &str) -> Option<&crate::staged::Flight> {
        self.active.get(key)
    }
    pub(crate) fn require_content_guard(&mut self) {
        for f in self.active.values_mut() {
            f.require_content_guard();
        }
    }
    pub(crate) fn end_wait(&mut self, key: &str) {
        if let Some(f) = self.active.get_mut(key) {
            f.drop_wait();
        }
    }
    pub(crate) fn ready(&self, key: &str) -> bool {
        self.states
            .get(key)
            .is_some_and(|s| s.state["readyWake"].is_object())
    }
    pub(crate) fn exchange(
        &mut self,
        mut input: Value,
        db: Option<&rusqlite::Connection>,
        host: bool,
    ) -> serde_json::Result<Reply> {
        let alias = input["tool"]["name"]
            .as_str()
            .filter(|s| crate::tool_bridge::text_alias(s))
            .map(|s| s == "qq_reply");
        let mapped_tool = input["op"] == "toolCall";
        if mapped_tool {
            input = match crate::tool_bridge::project(&input) {
                Ok(projected) => projected,
                Err(code) => return reject(&code),
            };
        }
        let owner = self.owner.as_ref().map(|(db, _)| db);
        let db = owner.or(db);
        if !host {
            if let Some(o) = input.as_object_mut() {
                for field in [
                    "_instruction",
                    "_hostEnqueue",
                    "_newContext",
                    "_reportJudge",
                ] {
                    o.remove(field);
                }
            }
        }
        let console = host && input["op"] == "consoleView";
        let notice = crate::notice::handles(input["op"].as_str().unwrap_or_default());
        let usage = crate::usage_records::handles(input["op"].as_str().unwrap_or_default());
        let ledger = crate::ledger::handles(input["op"].as_str().unwrap_or_default());
        let admin = host
            && input["canUseConsole"] == true
            && crate::console::memory_admin::permission(input["op"].as_str().unwrap_or_default())
                .is_some();
        let fact = admin
            || crate::profiles::permission(input["op"].as_str().unwrap_or_default()).is_some()
            || matches!(
                input["op"].as_str(),
                Some("addFact" | "archiveFact" | "restoreFact" | "recallFacts")
            );
        let tool = crate::session_tools::handles(input["op"].as_str().unwrap_or_default());
        let staged = tool
            || matches!(
                input["op"].as_str(),
                Some("prepare" | "complete" | "confirm" | "cancel" | "cliStream")
            );
        if !console
            && !usage
            && !ledger
            && !notice
            && !fact
            && !staged
            && !matches!(
                input["op"].as_str(),
                Some(
                    "incoming"
                        | "enqueue"
                        | "fire"
                        | "tick"
                        | "resume"
                        | "deliver"
                        | "searchHistory"
                        | "listHistoryPage"
                        | "getHistoryContext"
                )
            )
        {
            return reject("invalid_operation");
        }
        let Some(key) = input["key"].as_str().and_then(canonical) else {
            return reject("invalid_key");
        };
        if !admissible(&input, &key) {
            return reject("scope_mismatch");
        }
        input["key"] = Value::String(key.clone());
        // A revoked policy stays revoked even if this operation is denied.
        let mut policy = self.policies.get(&key).cloned();
        let send_explicit = input["canSendMessage"] == true;
        let mention_explicit = input["canAtMention"] == true;
        if input["op"] == "confirmSend" && input.get("canMarkRead").is_none() {
            input["canMarkRead"] = true.into();
        }
        let allowed = crate::session_policy::apply(&mut input, &mut policy);
        if mapped_tool
            && alias.is_some_and(|reply| {
                input["canUseTextAliases"] != true
                    || reply && input["canReply"] != true
                    || !self.active.get(&key).is_some_and(|f| {
                        f.granted("canUseTextAliases") && (!reply || f.granted("canReply"))
                    })
            })
        {
            return reject("tool_denied");
        }
        input["_verifiedReceipt"] =
            (host && matches!(input["op"].as_str(), Some("confirm" | "confirmSend"))).into();
        input["toolSendAllowed"] = (send_explicit && input["canSendMessage"] == true).into();
        input["canAtMention"] = (mention_explicit && input["canAtMention"] == true).into();
        if input["policy"].is_object() {
            if let Some(p) = policy {
                self.policies.insert(key.clone(), p);
            }
        }
        if !(host && input["op"] == "cancel")
            && (!allowed
                || (!matches!(input["op"].as_str(), Some("confirm" | "confirmSend"))
                    && (input["sessionAllowed"] == false || input["enabled"] == false)))
        {
            return reject("session_denied");
        }
        if notice || ledger || input["op"] == "prepare" {
            if let Some(policy) = self.policies.get(&key) {
                input["policy"] = policy.clone();
            }
        }
        let mut redact = input["canSendMessage"] == false
            || input["sessionAllowed"] == false
            || input["enabled"] == false
            || crate::incoming::paused(&input);
        if matches!(
            input["op"].as_str(),
            Some("searchHistory" | "listHistoryPage" | "getHistoryContext")
        ) {
            if input.get("turnId").is_some() {
                let Some(now) = crate::js::safe_seq_i64(input.get("now")) else {
                    return reject("invalid_clock");
                };
                if crate::incoming::paused(&input)
                    || !self.active.get(&key).is_some_and(|f| {
                        ["canReadHistory", "canReadRecent"]
                            .iter()
                            .all(|&flag| input[flag] == true && f.allows(&input, flag, now))
                    })
                {
                    return reject("tool_denied");
                }
            }
            return match crate::process_value(input, db, true) {
                Ok((value, escapes)) => Reply::new(value, escapes),
                Err(_) => reject("history_failed"),
            };
        }
        if !input["now"].is_number()
            || (matches!(input["op"].as_str(), Some("incoming" | "enqueue"))
                && !input["event"].is_object())
        {
            return reject("invalid_request");
        }
        if input["wake"].is_null() {
            input["wake"] = json!({});
        }
        if input["wake"].is_object() && input["wake"].get("preSleepWaitEnabled").is_none() {
            input["wake"]["preSleepWaitEnabled"] = false.into();
        }
        let now = input["now"].as_f64().unwrap_or_default() as i64;
        if ledger && mapped_tool {
            let Some(f) = self.active.get(&key) else {
                return reject("invalid_turn");
            };
            if f.granted("sharedOwner") != crate::ledger::owner(&input) {
                return reject("tool_denied");
            }
            input["sharedPublicApproved"] =
                (input["sharedPublicApproved"] == true && f.granted("sharedPublicApproved")).into();
            if input["op"] == "upsertSharedMemory" {
                if !crate::ledger::owner(&input)
                    && (!f.granted("allowPublic")
                        || input["policy"]["sharedMemory"]["allowCatWritePublic"] != true)
                {
                    return reject("tool_denied");
                }
                if input["content"]
                    .as_str()
                    .is_some_and(crate::content_guard::sensitive)
                {
                    return reject("content_blocked");
                }
            }
        }
        if fact || ledger || usage {
            let operator = host && input["consoleRead"] == true;
            if let Some(f) = self.active.get(&key) {
                for flag in [
                    "canReadHistory",
                    "canRecallProfiles",
                    "canReadSharedMemory",
                    "canWriteSharedMemory",
                    "canRecallFacts",
                    "canReadRecent",
                    "canReadUnread",
                ] {
                    input[flag] = (input[flag] == true && f.granted(flag)).into();
                }
            }
            return self.storage_operation(&input, &key, now, db, ledger, operator);
        }
        let mut flight = self.active.get(&key).cloned();
        let wake = flight.as_ref().map_or(&input["wake"], |f| f.wake()).clone();
        let compact = input["replyMode"] == "compact";
        let tx = match owner {
            Some(db) => db.unchecked_transaction().map(Some),
            None => crate::history::transaction(&input, db),
        };
        let Ok(tx) = tx else {
            return reject("history_failed");
        };
        // Consume a restart binding before dispatching work. A crash or an
        // interrupted turn may not revive an older, no longer valid context.
        if input["op"] == "prepare"
            && owner.is_some_and(|db| {
                db.execute("DELETE FROM model_resume_v1 WHERE scope=?1", [&key])
                    .is_err()
            })
        {
            return reject("history_failed");
        }
        let mut exists = true;
        let mut escapes = if let Some(saved) = self.states.get(&key) {
            if input.get("st").is_some() {
                return reject("state_override");
            }
            saved.restore(&mut input, flight.as_ref())
        } else {
            let stored = match owner {
                Some(db) => match session_store::load(db, &key, now) {
                    Ok(st) => st,
                    Err(_) => return reject("history_failed"),
                },
                None => None,
            };
            if let Some((mut state, tails)) = stored {
                if input.get("st").is_some() {
                    return reject("state_override");
                }
                session_store::apply_wake(&mut state, &wake);
                wake_config::ensure(&mut state, &wake, &key, now);
                Saved { state, tails }.restore(&mut input, None)
            } else {
                exists = false;
                if !initialize(&mut input, &key) {
                    return reject("invalid_seed");
                }
                Vec::new()
            }
        };

        if matches!(input["op"].as_str(), Some("incoming" | "enqueue")) {
            crate::notice::filter_recalled_quote(&mut input);
        }
        if matches!(input["op"].as_str(), Some("incoming" | "enqueue"))
            && input["normalizeEvent"] == true
            && !crate::segments::normalize(&mut input)
        {
            return Reply::new(json!({"key":key,"stored":false,"status":"ignored"}), vec![]);
        }
        if key.starts_with("group:") {
            if let Some(until) = input["st"]["mutedUntil"].as_f64().filter(|n| *n > 0.) {
                if until > now as f64 {
                    input["muted"] = true.into();
                    input["canSendMessage"] = false.into();
                    redact = true;
                } else {
                    input["st"]["mutedUntil"] = 0.into();
                }
            }
        }
        if host && input["op"] == "confirm" && input["_confirmedReply"].is_string() {
            let text = input["_confirmedReply"].clone();
            let messages = std::slice::from_ref(&text);
            let mut cuts = PreviewCuts::new(&input);
            let rows =
                crate::incoming::sent_rows(&input, messages, &input["sentMessageIds"], &mut cuts);
            escapes.extend(cuts.escapes);
            if db.is_some_and(|db| crate::history::record_sent_rows(db, &input, messages).is_err())
            {
                return reject("history_failed");
            }
            let mut st = input["st"].take();
            crate::incoming::store_sent(&input, &mut st, rows);
            crate::outbound::charge(&mut st, now, 1);
            let saved = Saved::capture(st, &escapes);
            if owner.is_some_and(|db| {
                session_store::save(db, &key, &saved.state, &saved.tails, flight.as_ref()).is_err()
            }) || tx.is_some_and(|tx| tx.commit().is_err())
            {
                return reject("history_failed");
            }
            self.states.insert(key, saved);
            return Reply::new(json!({"ok":true}), vec![]);
        }
        if host && flight.is_none() && input["refreshWakeDefaults"] == true {
            crate::wake_config::refresh(&mut input["st"], &wake);
        }
        if console {
            input["sessionExists"] = exists.into();
            if input["consoleView"] == "/api/session/reset" {
                let (value, more) = crate::console::view(&mut input);
                let reply = Reply::new(value, more)?;
                if reply.value["reset"] != true {
                    return Ok(reply);
                }
                if owner.is_some_and(|db| crate::session_store::remove(db, &key).is_err())
                    || tx.is_some_and(|t| t.commit().is_err())
                {
                    return reject("history_failed");
                }
                self.states.remove(&key);
                self.active.remove(&key);
                let prefix = format!("{key}:");
                self.seen.retain(|id| !id.starts_with(&prefix));
                return Ok(reply);
            }
            if input["consoleRead"] == true {
                let (value, more) = crate::console::view(&mut input);
                escapes.extend(more);
                return Reply::new(value, escapes);
            }
        }
        let expired = flight.as_ref().is_some_and(|f| f.expired(now));
        if expired {
            flight.take().unwrap().abandon(&mut input["st"]);
        }
        if flight.is_some() && !staged {
            if !notice && input["op"] != "enqueue" {
                return reject("session_busy");
            }
            input["busy"] = json!({"promptRunning":true});
        }
        let st = &input["st"];
        if input["op"] == "incoming"
            && (st["readyWake"].is_object()
                || crate::js::js_truthy(&st["pendingWakeTimer"])
                || st["rateLimitRetryTimer"].is_object()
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
        let accounting_only = redact && input["op"] == "confirm";
        let accounting_tool = input["op"] == "confirmSend"
            && (redact
                || flight
                    .as_ref()
                    .is_some_and(|f| !f.interaction_allowed(&input)));
        if accounting_tool {
            input["canMarkRead"] = false.into();
        }
        if redact && matches!(input["op"].as_str(), Some("incoming" | "deliver")) {
            // A one-shot turn never issued a send candidate. Preserve completion
            // for outcome accounting, but do not admit caller-claimed direct sends.
            if let Some(turn) = input["turn"].as_object_mut() {
                if let Some(events) = turn.remove("events").filter(Value::is_array) {
                    turn.insert("completed".into(), crate::stream::collect(&events).0.into());
                }
                for name in ["finalText", "sent", "sentMessages", "sentMessageIds"] {
                    turn.remove(name);
                }
            }
        }
        let usage = match input["op"].as_str() {
            Some("complete") => flight.as_ref().and_then(|f| f.usage_request(&input)),
            Some("incoming" | "deliver")
                if input["recordUsage"] == true
                    && input["usageTurn"].as_u64().is_some_and(|n| n > 0) =>
            {
                Some(
                    json!({"op":input["op"],"recordUsage":true,"usageTurn":input["usageTurn"],"key":key,"now":now,"delivered":input["delivered"]}),
                )
            }
            _ => None,
        };
        let explicit = input["turn"]["hadExplicitWakeConfig"] == true
            || input["turn"]["hadExplicitMarkRead"] == true;
        let delivered = input["delivered"] != false;
        let (mut output, new_escapes) = if console {
            let (mut reply, more) = crate::console::view(&mut input);
            if reply["ok"] != true {
                escapes.extend(more);
                return Reply::new(reply, escapes);
            }
            reply["st"] = input["st"].take();
            (reply, more)
        } else if notice {
            let mut response = crate::notice::process(&mut input);
            if response["action"] == "muted"
                && flight.as_ref().is_some_and(|f| !f.awaiting_confirmation())
            {
                flight.take().unwrap().abandon(&mut input["st"]);
            }
            response["st"] = input["st"].take();
            (response, vec![])
        } else if expired && staged {
            (
                json!({"st":input["st"].take(),"error":"turn_expired"}),
                vec![],
            )
        } else if staged {
            match crate::staged::run(input, now, &mut flight, db) {
                Ok(v) => v,
                Err(code) => {
                    if code == "invalid_cli_events" {
                        if let Some(f) = self.active.get_mut(&key) {
                            f.discard_cli();
                        }
                    }
                    return reject(code);
                }
            }
        } else {
            let Ok(v) = crate::process_value(input, db, true) else {
                return reject("history_failed");
            };
            v
        };
        if tool && !output["st"].is_object() {
            escapes.extend(new_escapes);
            return Reply::new(output, escapes);
        }
        if !output["st"].is_object() {
            return reject("processing_failed");
        }
        if delivered
            && (!staged || output["status"] == "finished")
            && output["turn"]["result"]["blocked"] == false
        {
            if output["turn"]["outcome"]["resetWakeConfig"] == true {
                output["st"]["wakeConfig"] = wake_config::default_config(&wake);
                output["st"]["bootstrapSent"] = true.into();
            } else if explicit
                || crate::message::handled_without_send(&output["turn"]["result"])
                || output["turn"]["outcome"]["turnReplied"] == true
            {
                wake_config::ensure(&mut output["st"], &wake, &key, now);
            }
        }
        if let Some(request) = usage {
            let Some(db) = db else {
                return reject("history_disabled");
            };
            if crate::usage_records::init(db)
                .and_then(|_| crate::usage_records::record(&request, &output, db))
                .is_err()
            {
                return reject("history_failed");
            }
        }
        if redact {
            crate::session_policy::redact(&mut output);
        }
        escapes.extend(new_escapes);
        output.as_object_mut().unwrap().remove("seenMessageIds");
        output["key"] = Value::String(key.clone());
        let tool_state =
            (tool || console).then(|| output.as_object_mut().unwrap().remove("st").unwrap());
        let wire = if accounting_tool {
            Some(
                json!({"key":key,"ok":output["ok"],"sent":output["sent"],"failed":output["failed"]}),
            )
        } else if tool {
            None
        } else if let Some(error) = output.get("error") {
            Some(json!({"error":error}))
        } else if output["status"] == "streaming" {
            Some(json!({"key":key,"turnId":output["turnId"],"status":"streaming"}))
        } else if accounting_only {
            Some(
                json!({"key":key,"turnId":output["turnId"],"status":output["status"],
                "receipt":{"markedCount":output["turn"]["result"]["markedCount"],"lastReadThroughSeq":output["st"]["lastReadThroughSeq"]},
                "turnReplied":output["turn"]["outcome"]["turnReplied"]==true}),
            )
        } else {
            compact.then(|| crate::session_reply::compact(&output))
        };
        let encoded = crate::encode(wire.as_ref().unwrap_or(&output), escapes.clone())?;
        let saved = Saved::capture(tool_state.unwrap_or_else(|| output["st"].take()), &escapes);
        if owner.is_some_and(|db| {
            session_store::save(db, &key, &saved.state, &saved.tails, flight.as_ref()).is_err()
        }) {
            return reject("history_failed");
        }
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
        if let Some(f) = flight {
            self.active.insert(key.clone(), f);
        } else {
            self.active.remove(&key);
        }
        self.states.insert(key, saved);
        Ok(Reply {
            value: wire.unwrap_or(output),
            escapes,
            encoded,
        })
    }
}

fn initialize(input: &mut Value, key: &str) -> bool {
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
                "activeMessageWait",
            ]
            .iter()
            .any(|&f| seed.get(f).is_some())
            || ["unread", "recentMessages"].iter().any(|&f| {
                seed.get(f).is_some_and(|v| {
                    v.as_array().is_none_or(|items| {
                        items
                            .iter()
                            .any(|m| !bound_to(m, key) || m.get("verifiedReceipt").is_some())
                    })
                })
            })
        {
            return false;
        }
    } else {
        input["st"] = initial(&input["wake"]);
    }
    true
}

impl Sessions {
    fn storage_operation(
        &self,
        input: &Value,
        key: &str,
        now: i64,
        db: Option<&rusqlite::Connection>,
        ledger: bool,
        operator: bool,
    ) -> serde_json::Result<Reply> {
        let Some(db) = db else {
            return reject("history_disabled");
        };
        let usage = crate::usage_records::handles(input["op"].as_str().unwrap_or_default());
        let profile = crate::profiles::permission(input["op"].as_str().unwrap_or_default());
        let admin =
            crate::console::memory_admin::permission(input["op"].as_str().unwrap_or_default());
        let flag = if let Some(flag) = admin.or(profile) {
            flag
        } else if usage {
            "canReadUsage"
        } else if ledger {
            if input["op"] == "querySharedMemory" {
                "canReadSharedMemory"
            } else {
                "canWriteSharedMemory"
            }
        } else if input["op"] == "recallFacts" {
            "canRecallFacts"
        } else {
            "canAppendMemory"
        };
        if input[flag] != true
            || crate::incoming::paused(&input)
            || match self.active.get(key) {
                Some(f) => !operator && !f.allows(input, flag, now),
                None => input.get("turnId").is_some(),
            }
        {
            return reject("tool_denied");
        }
        let Ok(tx) = db.unchecked_transaction() else {
            return reject("history_failed");
        };
        let result = if admin.is_some() {
            crate::console::memory_admin::run(db, input)
        } else if profile.is_some() {
            crate::profiles::run(db, input)
        } else if usage {
            crate::usage_records::init(db).and_then(|_| crate::usage_records::run(input, db))
        } else if ledger {
            crate::ledger::init(db).and_then(|_| crate::ledger::run(input, db))
        } else {
            crate::facts::init(db)
                .and_then(|_| crate::facts::run(db, input["op"].as_str().unwrap(), input))
        };
        let Ok(result) = result else {
            return reject("history_failed");
        };
        if admin.is_some() && result["ok"] != true {
            return Reply::new(result, vec![]);
        }
        let encoded = serde_json::to_string(&result)?;
        if tx.commit().is_err() {
            return reject("history_failed");
        }
        Ok(Reply {
            value: result,
            escapes: vec![],
            encoded,
        })
    }
}
