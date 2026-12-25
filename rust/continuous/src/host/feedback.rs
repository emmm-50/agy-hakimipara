//! The console and the model share a bounded journal, never a notification path.
use super::{Host, Result};
use chrono::{DateTime, SecondsFormat};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{hash_map::RandomState, HashMap, VecDeque};
use std::hash::BuildHasher;

#[derive(Default)]
pub(super) struct Feedback {
    entries: VecDeque<Value>,
    times: HashMap<String, VecDeque<i64>>,
}
const STORE: &str = "feedback_store_failed";
impl Feedback {
    pub fn load(db: &Connection) -> rusqlite::Result<Self> {
        db.execute_batch("CREATE TABLE IF NOT EXISTS console_feedback_v1(
            id TEXT PRIMARY KEY,scope TEXT NOT NULL,level TEXT NOT NULL,message TEXT NOT NULL,time TEXT NOT NULL)")?;
        let mut stmt=db.prepare("SELECT id,scope,level,message,time FROM console_feedback_v1 ORDER BY rowid DESC LIMIT 500")?;
        let mut this = Self::default();
        let entries=stmt.query_map([],|r| Ok(json!({"id":r.get::<_,String>(0)?,"key":r.get::<_,String>(1)?,"level":r.get::<_,String>(2)?,"message":r.get::<_,String>(3)?,"time":r.get::<_,String>(4)?})))?;
        for entry in entries {
            this.entries.push_front(entry?);
        }
        Ok(this)
    }
    fn add(
        &mut self,
        db: Option<&Connection>,
        now: i64,
        key: &str,
        args: &Value,
        config: &Value,
    ) -> Result<Value> {
        let raw = args["message"]
            .as_str()
            .map(crate::js::js_trim)
            .filter(|s| !s.is_empty())
            .ok_or("invalid_feedback")?;
        if crate::content_guard::sensitive(raw) {
            return Err("content_blocked");
        }
        let at = DateTime::from_timestamp_millis(now)
            .ok_or("invalid_clock")?
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let recent = self.times.entry(key.to_owned()).or_default();
        recent.retain(|&t| now - t < 3600000);
        if recent.len() >= 20 || recent.iter().filter(|&&t| now - t < 60000).count() >= 5 {
            return Ok(json!({"ok":false,"status":429,"error":"feedback_rate_limited"}));
        }
        let max = config["maxLength"].as_u64().unwrap_or(500).clamp(1, 65536) as usize;
        let units: Vec<_> = raw.encode_utf16().take(max + 1).collect();
        let cut = hakimi_bm25::text::truncate_text_cut(&units, max);
        let message = String::from_utf16_lossy(&units[..cut]);
        let level = args["level"]
            .as_str()
            .filter(|s| matches!(*s, "warning" | "error"))
            .unwrap_or("info");
        let id = format!("{now:x}-{:016x}", RandomState::new().hash_one(key));
        if let Some(db) = db {
            let tx = db.unchecked_transaction().map_err(|_| STORE)?;
            tx.execute(
                "INSERT INTO console_feedback_v1 VALUES(?,?,?,?,?)",
                [&id, key, level, &message, &at],
            )
            .map_err(|_| STORE)?;
            tx.execute("DELETE FROM console_feedback_v1 WHERE rowid IN (SELECT rowid FROM console_feedback_v1 ORDER BY rowid DESC LIMIT -1 OFFSET 500)",[]).map_err(|_|STORE)?;
            tx.commit().map_err(|_| STORE)?;
        }
        recent.push_back(now);
        self.entries
            .push_back(json!({"id":id,"key":key,"level":level,"message":message,"time":at}));
        if self.entries.len() > 500 {
            self.entries.pop_front();
        }
        Ok(json!({"ok":true,"key":key,"level":level,"message":message}))
    }
}
impl Host {
    pub(super) fn feedback(&mut self, input: &Value, tool: bool) -> Result<Value> {
        let req = &input["request"];
        let key = input["key"].as_str().unwrap_or_default();
        let db = self.sessions.persistent_db();
        if tool || req["method"] == "POST" && req["path"] == "/api/socialV2/feedback" {
            let mut cfg = self.request(key, "reportFeedback");
            if key.is_empty()
                || !crate::session_policy::apply(&mut cfg, &mut None)
                || crate::incoming::paused(&cfg)
                || cfg["canReportFeedback"] != true
                || (tool
                    && !self
                        .sessions
                        .flight(key)
                        .is_some_and(|f| f.allows(input, "canReportFeedback", self.now)))
            {
                return Err("tool_denied");
            }
            return self.feedback.add(
                db,
                self.now,
                key,
                if tool { input } else { &req["body"] },
                &cfg["feedback"],
            );
        }
        let clear = req["method"] == "POST" && req["path"] == "/api/socialV2/feedback-clear";
        if input["canReadFeedback"] != true
            || input["policy"]["canReadFeedback"] == false
            || (if clear {
                input["canClearFeedback"] != true || input["policy"]["canClearFeedback"] == false
            } else {
                req["method"] != "GET" || req["path"] != "/api/socialV2/feedback"
            })
        {
            return Err("console_denied");
        }
        let rows: Vec<_> = self
            .feedback
            .entries
            .iter()
            .filter(|v| {
                v["key"]
                    .as_str()
                    .is_some_and(|k| (key.is_empty() || k == key) && self.allowed(k))
            })
            .collect();
        if !clear {
            return Ok(json!({"ok":true,"entries":rows}));
        }
        let ids: std::collections::HashSet<_> = rows
            .iter()
            .filter_map(|v| v["id"].as_str().map(str::to_owned))
            .collect();
        if let Some(db) = db {
            let tx = db.unchecked_transaction().map_err(|_| STORE)?;
            for id in &ids {
                tx.execute("DELETE FROM console_feedback_v1 WHERE id=?", [id])
                    .map_err(|_| STORE)?;
            }
            tx.commit().map_err(|_| STORE)?;
        }
        self.feedback
            .entries
            .retain(|v| !ids.contains(v["id"].as_str().unwrap_or_default()));
        Ok(json!({"ok":true,"removed":ids.len()}))
    }
}
