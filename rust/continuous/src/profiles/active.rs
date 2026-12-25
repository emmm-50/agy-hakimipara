//! Same-session recent speakers only. History may fill an absent display
//! name, never introduce an unseen participant or affect activity ranking.
use super::*;
use crate::{history_store::nickname, session_tools::visible_recent};
use std::collections::HashMap;

#[derive(Default)]
struct Member {
    id: String,
    name: String,
    count: usize,
    last: i64,
    owner: bool,
}

fn display(v: &Value, id: &str) -> Option<String> {
    let name = nickname(v);
    (!matches!(name.as_str(), "" | "未知" | "私聊" | "null" | "undefined") && name != id)
        .then_some(name)
}

pub(crate) fn active(input: &Value, basis: &Value, db: Option<&Connection>) -> Result<Value> {
    let allowed = |k: &str| input[k] == true && basis[k] == true;
    if !allowed("canReadActiveMembers")
        || !allowed("canReadRecent")
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || crate::js::js_truthy(&input["paused"])
    {
        return Ok(json!({"ok":false,"error":"tool_denied"}));
    }
    let key = text(&input["key"]);
    let unread = allowed("canReadUnread");
    let mut members = Vec::<Member>::new();
    let mut index = HashMap::new();
    for row in visible_recent(&input["st"], unread) {
        if row["isSelf"] == true || row["recalled"] == true || row.is_null() {
            continue;
        }
        let id = uid(&row["userId"]);
        if key
            .strip_prefix("private:")
            .is_some_and(|peer| !id.is_empty() && id != peer)
        {
            continue;
        }
        // ingest already prefers group cards to nicknames for group events.
        let name = display(&row["sender"], &id);
        let identity = if id.is_empty() {
            format!("name:{}", name.as_deref().unwrap_or("未知"))
        } else {
            id.clone()
        };
        let pos = *index.entry(identity).or_insert_with(|| {
            members.push(Member {
                id,
                ..Member::default()
            });
            members.len() - 1
        });
        let m = &mut members[pos];
        let at = row["time"].as_i64().unwrap_or_default();
        if let Some(name) = name.filter(|_| m.name.is_empty() || at >= m.last) {
            m.name = name;
        }
        m.last = m.last.max(at);
        m.count += 1;
        m.owner |= row["isOwner"] == true;
    }
    members.sort_by(|a, b| b.count.cmp(&a.count).then(b.last.cmp(&a.last)));
    let mut output = vec![];
    for mut m in members
        .into_iter()
        .take(bounded(&input["limit"], 10, 1, 20) as usize)
    {
        if let Some(db) = db.filter(|_| {
            unread && allowed("canReadProfiles") && m.name.is_empty() && !m.id.is_empty()
        }) {
            let saved = db
                .query_row(
                    "SELECT nickname FROM member_profiles WHERE group_id=? AND user_id=?",
                    params![gid(key), m.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(saved) = saved {
                m.name = display(&saved.into(), &m.id).unwrap_or_default();
            }
        }
        let mut row = json!({"sender":if m.name.is_empty(){"未知"}else{&m.name},"count":m.count,"lastTime":m.last});
        if allowed("exposeUserId") {
            if !m.id.is_empty() {
                row["userId"] = m.id.into();
            }
            row["isOwner"] = m.owner.into();
        }
        output.push(row);
    }
    Ok(json!({"ok":true,"key":key,"members":output}))
}
