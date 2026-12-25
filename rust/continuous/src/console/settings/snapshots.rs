//! Match src/role-card.js retention and deduplication. The role itself is
//! part of the lookup key, so a snapshot ID alone cannot select another card.
use super::{content, name, Result, Settings};
use crate::content_guard::sensitive;
use serde_json::{json, Value};
use std::sync::Arc;
const CAP: usize = 20;

#[derive(Clone)]
pub(super) struct Snapshot {
    id: String,
    text: Arc<str>,
    saved: i64,
    reason: String,
}

pub(super) fn preview(s: &str) -> String {
    let mut out = String::new();
    let mut left = 80;
    for c in s.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
        if c.len_utf16() > left {
            break;
        }
        left -= c.len_utf16();
        out.push(c);
    }
    out
}

impl Settings {
    pub(super) fn backup(&mut self, role: &str, reason: &str, now: i64) -> Result<()> {
        let Some(old) = self.roles.get(role) else {
            return Ok(());
        };
        if sensitive(old) {
            return Err("unsafe_settings_text");
        }
        let list = self.snapshots.entry(role.into()).or_default();
        if list.first().is_some_and(|s| s.text.as_ref() == old) {
            return Ok(());
        }
        let mut id = String::new();
        for suffix in 0..=CAP {
            id = format!("{now}_{suffix:04x}");
            if !list.iter().any(|s| s.id == id) {
                break;
            }
        }
        list.insert(
            0,
            Snapshot {
                id,
                text: old.as_str().into(),
                saved: now,
                reason: reason.into(),
            },
        );
        list.truncate(CAP);
        Ok(())
    }

    pub(super) fn history(&self, role: &str, full: bool) -> Value {
        let list: Vec<_> = self
            .snapshots
            .get(role)
            .into_iter()
            .flatten()
            .map(|s| {
                let mut row = json!({"id":s.id,"savedAt":s.saved,"reason":s.reason});
                if full {
                    row["content"] = s.text.as_ref().into();
                } else {
                    row["role"] = role.into();
                    row["chars"] = s.text.encode_utf16().count().into();
                    row["preview"] = preview(&s.text).into();
                }
                row
            })
            .collect();
        list.into()
    }

    pub(super) fn load_history(&mut self, role: &str, raw: &str) -> Result<()> {
        const INVALID: &str = "invalid_snapshot";
        name(&json!(role))?;
        let rows: Vec<Value> = serde_json::from_str(raw).map_err(|_| INVALID)?;
        if rows.len() > CAP {
            return Err(INVALID);
        }
        let mut list = vec![];
        for row in rows {
            let id = row["id"]
                .as_str()
                .filter(|s| {
                    (6..=80).contains(&s.len())
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                })
                .ok_or(INVALID)?;
            let saved = row["savedAt"].as_i64().filter(|n| *n >= 0).ok_or(INVALID)?;
            let reason = row["reason"]
                .as_str()
                .filter(|s| matches!(*s, "before_rollback" | "before_update" | "before_delete"))
                .ok_or(INVALID)?;
            let text = content(&row["content"])?;
            if sensitive(&text) || list.iter().any(|s: &Snapshot| s.id == id) {
                return Err(INVALID);
            }
            list.push(Snapshot {
                id: id.into(),
                saved,
                reason: reason.into(),
                text: text.into(),
            });
        }
        self.snapshots.insert(role.into(), list);
        Ok(())
    }

    pub(super) fn rollback(&mut self, role: &str, id: &str, now: i64) -> Result<Value> {
        let text = self
            .snapshots
            .get(role)
            .into_iter()
            .flatten()
            .find(|s| s.id == id)
            .map(|s| s.text.to_string())
            .ok_or("snapshot_not_found")?;
        if self.roles.get(role) != Some(&text) {
            self.backup(role, "before_rollback", now)?;
            self.roles.insert(role.into(), text.clone());
        }
        Ok(
            json!({"ok":true,"name":role,"content":text,"chars":text.encode_utf16().count(),"snapshots":self.history(role,false)}),
        )
    }
}
