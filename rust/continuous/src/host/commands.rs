//! Non-model replies have their own receipts. Only the process owning the
//! candidate can accept a confirmation; these never advance a model cursor.
use super::{Host, Output, Result};
use crate::{js::js_to_string, sessions::Reply};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{hash_map::RandomState, HashMap, VecDeque};
use std::hash::BuildHasher;

struct Sent {
    key: String,
    text: String,
    expires: i64,
    source: String,
}
#[derive(Default)]
pub(super) struct Commands {
    pending: HashMap<String, Sent>,
    seen: VecDeque<String>,
}
impl Commands {
    pub fn active(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn busy(&self, key: &str) -> bool {
        self.pending.values().any(|p| p.key == key)
    }
    pub fn expire(&mut self, now: i64, out: &mut Output) {
        self.pending.retain(|id, p| {
            if p.expires > now {
                out.due(p.expires);
                return true;
            }
            out.simple(json!({"type":"cancelled","key":p.key,"turnId":id,"source":p.source}));
            false
        });
    }
    fn duplicate(&mut self, id: String) -> bool {
        if self.seen.contains(&id) {
            return true;
        }
        if self.seen.len() >= 500 {
            self.seen.pop_front();
        }
        self.seen.push_back(id);
        false
    }
}
impl Host {
    pub(super) fn operator_message(
        &mut self,
        req: &Value,
        key: &str,
        db: Option<&Connection>,
        out: &mut Output,
    ) -> Result<bool> {
        let event = &req["event"];
        let owner = js_to_string(&req["policy"]["ownerQQ"]);
        let is_owner = event["user_id"].is_string() || event["user_id"].is_number();
        let is_owner = is_owner && js_to_string(&event["user_id"]) == owner;
        let first = event["message"].as_str().or_else(|| {
            event["message"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["type"] != "reply"))
                .and_then(|s| s["data"]["text"].as_str())
        });
        if !self.settings.silent() && !first.is_some_and(|s| s.trim_start().starts_with('/')) {
            return Ok(false);
        }
        let ignored = json!({"key":key,"status":"ignored","stored":false}).to_string();
        let mut checked = req.clone();
        if !crate::session_policy::apply(&mut checked, &mut None) {
            return Err("session_denied");
        }
        if self.settings.silent() && !is_owner {
            out.result = ignored;
            return Ok(true);
        }
        crate::segments::normalize(&mut checked);
        let plain = checked["turn"]["plain"].as_str().unwrap_or_default().trim();
        if !plain.starts_with('/') {
            return Ok(false);
        }
        if !is_owner || checked["isOwner"] != true {
            out.result = ignored;
            return Ok(true);
        }
        if !matches!(
            plain,
            "/reset" | "/new" | "/role" | "/status" | "/active" | "/speak" | "/quiet" | "/silent"
        ) && !plain.starts_with("/role ")
        {
            return Ok(false);
        }
        if crate::incoming::paused(&checked)
            || checked["canUseConsole"] != true
            || checked["policy"]["canUseConsole"] == false
        {
            return Err("console_denied");
        }
        if self.commands.busy(key) {
            return Err("session_busy");
        }
        let mid = event
            .get("message_id")
            .or_else(|| event.get("msg_id"))
            .filter(|v| v.is_string() || v.is_number())
            .map(js_to_string);
        if let Some(mid) = mid {
            if self.sessions.seen_in(key, &mid) || self.commands.duplicate(format!("{key}:{mid}")) {
                out.result = ignored;
                return Ok(true);
            }
        }
        let input = self.request(key, "console");
        let reply = if matches!(plain, "/reset" | "/new") {
            if input["canResetSession"] != true || input["policy"]["canResetSession"] == false {
                return Err("console_denied");
            }
            if self
                .sessions
                .flight(key)
                .is_some_and(|f| f.awaiting_confirmation())
            {
                return Err("session_busy");
            }
            let reset = json!({"op":"console","key":key,"request":{"method":"POST","path":"/api/session/reset","body":{"key":key}}});
            let res = self.console(reset, db, out)?;
            if !res.contains("\"reset\":true") {
                out.result = res;
                return Ok(true);
            }
            "已重置会话，下次消息将开新上下文".into()
        } else {
            let flag = if plain == "/status" {
                "canReadStatus"
            } else {
                "canManageRoles"
            };
            if checked[flag] != true || checked["policy"][flag] == false {
                return Err("console_denied");
            }
            self.settings
                .owner_command(&input, plain, self.sessions.persistent_db())
                .ok_or("invalid_command")?
        };
        self.due.clear();
        self.immediate(key, "command", &json!({"text":reply}), out)?;
        Ok(true)
    }
    pub(super) fn immediate(
        &mut self,
        key: &str,
        source: &str,
        body: &Value,
        out: &mut Output,
    ) -> Result<()> {
        let mut req = self.request(key, "console");
        let can_send = crate::session_policy::apply(&mut req, &mut None)
            && req["canSendMessage"] == true
            && req["auditAllowed"] == true
            && !crate::incoming::paused(&req)
            && self.settings.enabled()
            && (source == "command"
                || !self.settings.silent()
                || key.strip_prefix("private:") == Some(&js_to_string(&req["ownerQQ"])))
            && !self.commands.busy(key)
            && self.commands.pending.len() < 64;
        let muted = self
            .sessions
            .send_budget(key, self.now, &mut req)
            .map_err(|_| "history_failed")?;
        out.result = json!({"ok":true,"key":key,"source":source,"status":"not_sent"}).to_string();
        if !can_send || muted {
            return Ok(());
        }
        let text = body["text"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("empty_reply")?;
        if crate::content_guard::sensitive(text) {
            return Ok(());
        }
        let mut candidate = json!({"kind":"reply","messages":[text]});
        let send = req["send"].clone();
        let mut plan = crate::outbound::reserve(&mut req, &send, &mut candidate, self.now, true);
        if plan["messages"] != json!([text]) {
            return Ok(());
        }
        if source == "template" {
            let id = js_to_string(&body["userId"]);
            if req["canAtMention"] != true
                || self.config["permissions"]["canAtMention"] != true
                || crate::sessions::canonical(&format!("private:{id}")).is_none()
            {
                return Ok(());
            }
            plan["atUserId"] = id.into();
        }
        plan["wire"] = crate::wire::render(key, &plan, &json!({}));
        if source == "template" && plan["wire"]["bubbles"][0][1]["type"] == "text" {
            let text = plan["wire"]["bubbles"][0][1]["data"]["text"]
                .as_str()
                .unwrap_or_default();
            plan["wire"]["bubbles"][0][1]["data"]["text"] = format!(" {text}").into();
        }
        if !plan["wire"]["bubbles"].is_array() {
            return Ok(());
        }
        if source == "repeat"
            && body["segments"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v["type"] == "face"))
        {
            let mut safe = vec![];
            for segment in body["segments"].as_array().unwrap() {
                match segment["type"].as_str() {
                    Some("text") => {
                        safe.push(json!({"type":"text","data":{"text":segment["data"]["text"]}}))
                    }
                    Some("face") => {
                        let id = js_to_string(&segment["data"]["id"]);
                        if id.is_empty() || id.len() > 8 || !id.bytes().all(|c| c.is_ascii_digit())
                        {
                            return Ok(());
                        }
                        safe.push(json!({"type":"face","data":{"id":id}}));
                    }
                    _ => return Ok(()),
                }
            }
            plan["wire"]["bubbles"] = json!([safe]);
        }
        let id = format!(
            "local-{:016x}{:016x}",
            RandomState::new().hash_one(key),
            RandomState::new().hash_one(self.now)
        );
        self.commands.pending.insert(
            id.clone(),
            Sent {
                key: key.into(),
                text: text.into(),
                expires: self.now.saturating_add(60000),
                source: source.into(),
            },
        );
        out.result=json!({"ok":true,"key":key,"source":source,"status":"awaiting_confirmation","turnId":id}).to_string();
        out.simple(json!({"type":"send","key":key,"turnId":id,"source":source,"plan":plan}));
        Ok(())
    }
    pub(super) fn confirm_immediate(
        &mut self,
        id: &str,
        v: &Value,
        db: Option<&Connection>,
        out: &mut Output,
    ) -> Result<()> {
        let p = self.commands.pending.get(id).ok_or("invalid_turn")?;
        if self.now >= p.expires {
            return Err("turn_expired");
        }
        let sent = if let Some(messages) = v.get("sentMessages") {
            if messages == &json!([]) {
                false
            } else if messages == &json!([p.text]) {
                true
            } else {
                return Err("invalid_confirmation");
            }
        } else {
            v["sent"].as_bool().ok_or("invalid_confirmation")?
        };
        if v.get("sent").is_some_and(|v| v != sent)
            || v.get("sentMessageIds").is_some_and(|v| {
                v.as_array().is_none_or(|ids| {
                    ids.len() != usize::from(sent)
                        || ids
                            .iter()
                            .any(|x| !(x.is_null() || x.is_number() || x.is_string()))
                })
            })
        {
            return Err("invalid_confirmation");
        }
        if sent {
            let mut req = self.request(&p.key, "confirm");
            req["_confirmedReply"] = p.text.clone().into();
            req["sentMessageIds"] = v["sentMessageIds"].clone();
            let reply = self.call(req, db)?;
            if reply.value.get("error").is_some() {
                return Err("history_failed");
            }
        }
        let p = self.commands.pending.remove(id).unwrap();
        out.result=json!({"ok":true,"key":p.key,"source":p.source,"status":"finished","sent":sent,"deliveryUnknown":v["deliveryUnknown"]==true}).to_string();
        Ok(())
    }
}
impl Output {
    pub(super) fn simple(&mut self, v: Value) {
        self.effect(
            v,
            &Reply {
                value: Value::Null,
                escapes: vec![],
                encoded: String::new(),
            },
        )
    }
}
