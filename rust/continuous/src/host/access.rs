//! Console restrictions are additional vetoes. They never replace the startup
//! policy (especially allowAllWhenEmpty, owner exceptions and role overrides).
use super::{Host, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

const ACTIONS: [&str; 10] = [
    "sendText",
    "atMention",
    "atAll",
    "sendForward",
    "sendSticker",
    "sendVoice",
    "sendImage",
    "sendPoke",
    "emojiLike",
    "deleteMsg",
];
#[derive(Default)]
pub(super) struct Access {
    disabled: BTreeSet<String>,
    matrix: Value,
    pub paused: bool,
    judge: Value,
    counts: HashMap<String, [u64; 3]>,
}
fn normalize(raw: &Value) -> Value {
    let (mode, threshold) = crate::message::normalize_silence_config(raw);
    json!({"mode":mode,"threshold":threshold})
}
impl Access {
    pub fn open(config: &Value, owner: Option<&Connection>) -> Result<Self> {
        let mut this = Self {
            judge: normalize(&config["silenceJudge"]),
            matrix: json!({}),
            ..Default::default()
        };
        if config["persistConsoleSettings"] == true {
            let db = owner.ok_or("persistent_sessions_required")?;
            db.execute_batch("CREATE TABLE IF NOT EXISTS console_restrictions_v1(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL)").map_err(|_|"settings_store_failed")?;
            use rusqlite::OptionalExtension;
            if let Some(text) = db
                .query_row(
                    "SELECT body FROM console_restrictions_v1 WHERE id=1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|_| "settings_store_failed")?
            {
                let body: Value =
                    serde_json::from_str(&text).map_err(|_| "settings_store_failed")?;
                this.disabled = serde_json::from_value(body["disabled"].clone())
                    .map_err(|_| "settings_store_failed")?;
                this.matrix = body["matrix"].clone();
                this.paused = body["paused"] == true;
                if config["permissions"]["canManageSilence"] == true
                    && config["policy"]["canManageSilence"] != false
                {
                    this.judge = normalize(&body["judge"]);
                }
            }
        }
        Ok(this)
    }
    pub fn image_limit(&self, base: &Value) -> usize {
        Self::effective_limit(base, &self.matrix)
    }
    fn effective_limit(base: &Value, matrix: &Value) -> usize {
        let base = base["limits"]["maxImagesPerTurn"]
            .as_u64()
            .unwrap_or(2)
            .min(20);
        let extra = matrix["limits"]["maxImagesPerTurn"].as_u64().unwrap_or(0);
        (if base == 0 || extra == 0 {
            base.max(extra)
        } else {
            base.min(extra)
        }) as usize
    }
    pub fn apply(&self, key: &str, input: &mut Value) {
        if self.disabled.contains(key) {
            input["policy"]["sessionAllowed"] = false.into();
        }
        if self.paused {
            input["paused"] = true.into();
        }
        if input["op"] == "enqueue" {
            input["turn"] = self.judge.clone();
            input["_reportJudge"] = true.into();
        }
        if input["op"] == "console" {
            input["silenceJudge"] = self.judge.clone();
        }
        if let Some(id) = key.strip_prefix("group:") {
            if let Some(seconds) = self.matrix["limits"]["pokeCooldownSec"].as_u64() {
                let floor = input["policy"]["botPermissions"]["limits"]["pokeCooldownSec"]
                    .as_u64()
                    .unwrap_or(60);
                input["policy"]["botPermissions"]["limits"]["pokeCooldownSec"] =
                    seconds.max(floor).into();
            }
            let matrix = &mut input["policy"]["botPermissions"];
            for name in ACTIONS {
                if self.matrix["global"][name] == false
                    || self.matrix["roles"]["autonomous"][name] == false
                    || self.matrix["groups"][id][name] == false
                {
                    matrix["groups"][id][name] = false.into();
                }
            }
        }
    }
    pub fn record(&mut self, key: &str, dispatch: &Value) {
        if let Some(skip) = dispatch["wouldSkip"].as_bool() {
            let c = self.counts.entry(key.to_owned()).or_default();
            c[0] += 1;
            c[1] += u64::from(skip);
            c[2] += u64::from(dispatch["action"] == "blocked");
        }
    }
}
fn ids(key: &str) -> Option<(&str, &str)> {
    let (kind, id) = key.split_once(':')?;
    Some((if kind == "group" { "groups" } else { "private" }, id))
}
impl Host {
    fn ceiling(&self) -> BTreeSet<String> {
        let p = &self.config["policy"];
        let mut keys = BTreeSet::new();
        for (kind, plural) in [("group", "groups"), ("private", "privates")] {
            for id in p["allow"]
                .get(kind)
                .unwrap_or(&p["allow"][plural])
                .as_array()
                .into_iter()
                .flatten()
                .chain(p.get("ownerQQ").filter(|_| kind == "private"))
            {
                let Some(k) =
                    crate::sessions::canonical(&format!("{kind}:{}", crate::js::js_to_string(id)))
                else {
                    continue;
                };
                let mut req = super::input::request(&self.config, &k, "console", self.now);
                if crate::session_policy::apply(&mut req, &mut None) {
                    keys.insert(k);
                }
            }
        }
        keys
    }
    pub(super) fn access(&mut self, path: &str, post: bool, input: &Value) -> Result<Value> {
        let flag = match path {
            "/api/whitelist" => "canManageWhitelist",
            "/api/permissions" => "canManagePermissions",
            "/api/socialV2/activity" => "canManageActivity",
            _ => "canManageSilence",
        };
        let admin = input[flag] == true && input["policy"][flag] != false;
        let key = input["key"].as_str().unwrap_or_default();
        if post && (!admin || !key.is_empty()) || !post && input["canReadStatus"] != true {
            return Err("console_denied");
        }
        let b = &input["request"]["body"];
        if post && !b.is_object() {
            return Err("invalid_console_request");
        }
        let mut disabled = self.access.disabled.clone();
        let mut matrix = self.access.matrix.clone();
        let mut paused = self.access.paused;
        let mut judge = self.access.judge.clone();
        let mut ceiling = self.ceiling();
        if !key.is_empty() {
            ceiling.retain(|k| k == key);
        }
        let mut out = match path {
            "/api/whitelist" => {
                let owner = crate::js::js_to_string(&input["policy"]["ownerQQ"]);
                if post {
                    if b.get("ownerQQ")
                        .is_some_and(|v| crate::js::js_to_string(v) != owner)
                    {
                        return Err("owner_immutable");
                    }
                    for field in ["groups", "private"] {
                        for action in ["allow", "deny"] {
                            let Some(value) = b[action].get(field) else {
                                continue;
                            };
                            let mut chosen = BTreeSet::new();
                            for id in value.as_array().ok_or("invalid_whitelist")? {
                                let k = format!(
                                    "{}:{}",
                                    if field == "groups" {
                                        "group"
                                    } else {
                                        "private"
                                    },
                                    crate::js::js_to_string(id)
                                );
                                if !ceiling.contains(&k) {
                                    return Err("scope_denied");
                                }
                                chosen.insert(k);
                            }
                            if action == "allow" {
                                for k in ceiling.iter().filter(|k| ids(k).unwrap().0 == field) {
                                    if chosen.contains(k) {
                                        disabled.remove(k);
                                    } else if *k != format!("private:{owner}") {
                                        disabled.insert(k.to_owned());
                                    }
                                }
                            } else {
                                disabled.extend(chosen);
                            }
                        }
                    }
                }
                let mut result = json!({"allow":{"groups":[],"private":[]},"deny":{"groups":[],"private":[]},"partial":true});
                for k in &ceiling {
                    let (field, id) = ids(k).unwrap();
                    let denied = disabled.contains(k);
                    if field == "private" && id == owner && !denied {
                        result["ownerQQ"] = id.into();
                    }
                    if !denied || admin {
                        result[if denied { "deny" } else { "allow" }][field]
                            .as_array_mut()
                            .unwrap()
                            .push(id.into());
                    }
                }
                result
            }
            "/api/permissions" => {
                if post {
                    for (field, v) in b.as_object().unwrap() {
                        match field.as_str() {
                            "global" => patch(&mut matrix["global"], v)?,
                            "roles" => patch(&mut matrix["roles"]["autonomous"], &v["autonomous"])?,
                            "groups" => {
                                for (id, row) in v.as_object().ok_or("invalid_permissions")? {
                                    let group = format!("group:{id}");
                                    if !ceiling.contains(&group) || disabled.contains(&group) {
                                        return Err("scope_denied");
                                    }
                                    patch(&mut matrix["groups"][id], row)?;
                                }
                            }
                            "limits" => {
                                if let Some(value) = v.get("maxImagesPerTurn") {
                                    matrix["limits"]["maxImagesPerTurn"] = value
                                        .as_u64()
                                        .filter(|n| *n <= 20)
                                        .ok_or("invalid_permissions")?
                                        .into();
                                }
                                if let Some(value) = v.get("pokeCooldownSec") {
                                    let ceiling = value
                                        .as_u64()
                                        .filter(|s| *s <= 3600)
                                        .ok_or("invalid_permissions")?;
                                    matrix["limits"]["pokeCooldownSec"] = ceiling.into();
                                }
                            }
                            _ => return Err("invalid_permissions"),
                        }
                    }
                }
                let base = &input["policy"]["botPermissions"];
                let mut cfg = json!({"global":{},"roles":{"autonomous":{}},"groups":{}});
                cfg["limits"]["pokeCooldownSec"] = matrix["limits"]["pokeCooldownSec"]
                    .as_u64()
                    .unwrap_or(0)
                    .max(base["limits"]["pokeCooldownSec"].as_u64().unwrap_or(60))
                    .into();
                let lim = Access::effective_limit(base, &matrix);
                cfg["limits"]["maxImagesPerTurn"] = lim.into();
                let groups: Vec<_> = ceiling
                    .iter()
                    .filter(|k| !disabled.contains(*k))
                    .filter_map(|k| k.strip_prefix("group:"))
                    .collect();
                for name in ACTIONS {
                    cfg["global"][name] =
                        (base["global"][name] != false && matrix["global"][name] != false).into();
                    cfg["roles"]["autonomous"][name] = (base["roles"]["autonomous"][name] != false
                        && matrix["roles"]["autonomous"][name] != false)
                        .into();
                    for &id in &groups {
                        cfg["groups"][id][name] = (crate::session_policy::action(base, id, name)
                            && matrix["global"][name] != false
                            && matrix["roles"]["autonomous"][name] != false
                            && matrix["groups"][id][name] != false)
                            .into();
                    }
                }
                json!({"config":cfg,"allowGroups":groups,"supportedActions":ACTIONS,"partial":true})
            }
            "/api/socialV2/activity" => {
                if post {
                    paused = b["paused"].as_bool().ok_or("invalid_activity")?;
                }
                json!({"paused":paused||input["policy"]["paused"]==true||input["policy"]["socialV2"]["paused"]==true})
            }
            _ => {
                if post {
                    for field in ["mode", "threshold"] {
                        if let Some(v) = b.get(field) {
                            judge[field] = v.clone()
                        }
                    }
                    judge = normalize(&judge);
                }
                let mut counts = [0u64; 3];
                if !post || b["resetStats"] != true {
                    for (k, row) in &self.access.counts {
                        if (key.is_empty() || k == key) && self.allowed(k) {
                            for i in 0..3 {
                                counts[i] += row[i];
                            }
                        }
                    }
                }
                let [n, skip, blocked] = counts;
                json!({"config":judge,"stats":{"totalEvaluated":n,"wouldSkip":skip,"actuallyBlocked":blocked,"skipRatePct":(skip*100+n/2)/n.max(1),"estimatedSavedTokens":blocked*18000}})
            }
        };
        if post {
            if self.config["persistConsoleSettings"] == true {
                self.sessions.persistent_db().ok_or("persistent_sessions_required")?.execute(
                    "INSERT OR REPLACE INTO console_restrictions_v1 VALUES(1,?)",
                    [json!({"paused":paused,"matrix":matrix,"disabled":disabled,"judge":judge}).to_string()]
                ).map_err(|_|"settings_store_failed")?;
            }
            if path == "/api/silence-judge" && b["resetStats"] == true {
                self.access.counts.clear();
            }
            if paused && !self.access.paused {
                self.sessions
                    .clear_schedules(&self.keys.iter().cloned().collect::<Vec<_>>());
            }
            self.access.disabled = disabled;
            self.access.matrix = matrix;
            self.access.paused = paused;
            self.access.judge = judge;
            self.due.clear();
        }
        out["ok"] = true.into();
        out["readOnly"] = (!admin).into();
        Ok(out)
    }
}

fn patch(target: &mut Value, fields: &Value) -> Result<()> {
    for (name, v) in fields.as_object().ok_or("invalid_permissions")? {
        if !v.is_boolean() {
            return Err("invalid_permissions");
        }
        if ACTIONS.contains(&name.as_str()) {
            target[name] = v.clone();
        }
    }
    Ok(())
}
