//! Conservative local rule pass. Preserve manual fields; infer only from the
//! selected participant's own messages in this exact conversation.
use super::*;
use std::collections::BTreeMap;

fn tag(value: &str) -> bool {
    let len = value.chars().count();
    (2..=14).contains(&len)
        && !value.bytes().all(|b| b.is_ascii_digit())
        && ![
            "这个", "那个", "真的", "我们", "你们", "知道", "什么", "不是", "一下", "还是", "怎么",
            "大家", "图片", "表情", "哈哈", "可以", "消息", "就是", "http", "https", "com", "qq",
        ]
        .contains(&value)
        && !value.starts_with(['我', '你', '他', '她', '这', '那'])
        && !value.contains(['的', '了', '吗', '呢', '吧'])
        && !crate::sensitive_text(value)
}
#[derive(Default)]
struct Notes {
    tags: BTreeMap<String, usize>,
    aliases: Vec<String>,
    facts: Vec<(String, &'static str)>,
    slots: [usize; 4],
}
impl Notes {
    fn observe(&mut self, message: &str, time: i64) {
        if crate::sensitive_text(message) || message.contains("://") || message.contains("[CQ:") {
            return;
        }
        self.slots[((time.div_euclid(3_600_000) + 8).rem_euclid(24) / 6) as usize] += 1;
        for word in message.split(|c: char| {
            !c.is_alphanumeric() || "的了着过和与跟在把被给让吗呢吧啊呀哦嗯".contains(c)
        }) {
            let word = word.to_ascii_lowercase();
            if tag(&word) && (word.is_ascii() || word.chars().count() <= 6) {
                *self.tags.entry(word).or_default() += 1;
            }
        }
        if message.encode_utf16().count() > 160 {
            return;
        }
        for part in message.split(['，', '。', '！', ',', '.', '!', '；', ';', '\n']) {
            let part = part.trim();
            for prefix in ["叫我", "大家叫我", "我叫", "可以叫我"] {
                if let Some(name) = part.strip_prefix(prefix).map(str::trim).filter(|v| {
                    (2..=12).contains(&v.chars().count()) && v.chars().all(char::is_alphanumeric)
                }) {
                    if self.aliases.len() < 5 && !self.aliases.iter().any(|a| a == name) {
                        self.aliases.push(name.into())
                    }
                }
            }
            if self.facts.len() >= 4 {
                continue;
            }
            for (prefix, label, category) in [
                ("我不喜欢吃", "不太吃", "喜好"),
                ("我不爱吃", "不太吃", "喜好"),
                ("我喜欢吃", "爱吃", "喜好"),
                ("我爱吃", "爱吃", "喜好"),
                ("我喜欢", "喜欢", "喜好"),
                ("我最喜欢", "喜欢", "喜好"),
                ("我很喜欢", "喜欢", "喜好"),
                ("我特别喜欢", "喜欢", "喜好"),
                ("我平时在玩", "平时常接触", "生活"),
                ("我最近在学", "平时常接触", "生活"),
                ("我经常在用", "平时常接触", "生活"),
                ("我在玩", "平时常接触", "生活"),
            ] {
                let Some(value) = part.strip_prefix(prefix).map(str::trim) else {
                    continue;
                };
                if (2..=20).contains(&value.chars().count())
                    && !value.starts_with(['你', '他', '她', '它', '这', '那', '啥'])
                    && !value.contains(['?', '？', '[', ']'])
                {
                    let content = format!("{label} {value}");
                    if crate::facts::acceptable(&content)
                        && !self.facts.iter().any(|(old, _)| old == &content)
                    {
                        self.facts.push((content, category))
                    }
                    let value = value.to_ascii_lowercase();
                    if tag(&value) {
                        *self.tags.entry(value).or_default() += 1;
                    }
                }
                break;
            }
        }
    }
    fn merge(&self, old: &Value, limit: usize) -> Vec<String> {
        let mut values = Vec::new();
        let mut candidates = self
            .tags
            .iter()
            .filter(|(_, n)| **n >= 2)
            .collect::<Vec<_>>();
        candidates.sort_by_key(|(s, n)| std::cmp::Reverse((**n, s.chars().count())));
        for value in old
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| tag(s))
            .chain(candidates.iter().take(5).map(|(s, _)| s.as_str()))
        {
            let low = value.to_ascii_lowercase();
            if values
                .iter()
                .any(|old: &String| old.to_ascii_lowercase().contains(&low))
            {
                continue;
            }
            if let Some(index) = values
                .iter()
                .position(|o| low.contains(&o.to_ascii_lowercase()))
            {
                values[index] = value.to_owned()
            } else {
                values.push(value.to_owned())
            }
        }
        values.truncate(limit);
        values
    }
}

fn consolidate(
    db: &Connection,
    key: &str,
    uid: &str,
    now: i64,
    full: bool,
    force: bool,
) -> Result<Value> {
    let current = crate::profiles::run(
        db,
        &json!({"op":"getProfile","key":key,"userId":uid,"canReadProfiles":true}),
    )?;
    if current["ok"] != true {
        return Ok(fail("profile_not_found"));
    }
    let profile = &current["profile"];
    let mut notes = Notes::default();
    let mut stmt=db.prepare("SELECT text,created_at FROM raw_events WHERE scope=? AND user_id=? AND is_self=0 ORDER BY created_at DESC,id DESC LIMIT ?")?;
    let mut rows = stmt.query(params![key, uid, if full { 80 } else { 60 }])?;
    let mut n = 0;
    while let Some(row) = rows.next()? {
        notes.observe(&row.get::<_, String>(0)?, row.get(1)?);
        n += 1;
    }
    let old = &profile["tags"];
    let tags = notes.merge(old, if full { 8 } else { 6 });
    let changed = json!(tags) != *old;
    let added = tags
        .iter()
        .filter(|tag| {
            !old.as_array()
                .is_some_and(|a| a.iter().any(|v| v == tag.as_str()))
        })
        .count();
    let removed = old
        .as_array()
        .map_or(0, Vec::len)
        .saturating_sub(tags.len() - added);
    let mut update = json!({"key":key,"now":now,"op":"upsertProfile","userId":uid,"canWriteProfiles":true,"tags":tags});
    if !full {
        if changed {
            crate::profiles::run(db, &update)?;
        }
        return Ok(json!({"ok":true,"updated":changed}));
    }
    let mut aliases = profile["aliases"].as_array().cloned().unwrap_or_default();
    let before = aliases.len();
    for alias in notes.aliases {
        if aliases.len() < 8 && profile["nickname"] != alias && !aliases.iter().any(|v| v == &alias)
        {
            aliases.push(alias.into())
        }
    }
    let aliases_added = aliases.len() - before;
    if aliases_added > 0 {
        update["aliases"] = aliases.into()
    }
    let private = key.starts_with("private:");
    let (relation, summary) = if private {
        ("dmRelation", "dmSummary")
    } else {
        ("relation", "summary")
    };
    let count = profile["msgCount"].as_i64().unwrap_or(0).max(n);
    let close = profile["interactionCount"].as_i64().unwrap_or(0) >= 5;
    let inferred = if private {
        if close || count >= 20 {
            "私聊常联系好友"
        } else {
            "私聊认识的好友"
        }
    } else if close || count >= 40 {
        "高频互动活跃群友"
    } else if count >= 10 {
        "熟识群友"
    } else {
        "群里冒泡群友"
    };
    let old_relation = text(&profile[relation]);
    let relation_changed =
        (force || old_relation.is_empty()) && count > 0 && inferred != old_relation;
    if relation_changed {
        update[relation] = inferred.into()
    }
    let old_summary = text(&profile[summary]);
    let auto = [
        "私聊好友",
        "私聊常联系好友",
        "私聊认识的好友",
        "高频互动活跃群友",
        "熟识群友",
        "群里冒泡群友",
        "群聊成员",
    ]
    .iter()
    .any(|s| old_summary.starts_with(*s))
        && old_summary.contains("（累计 ");
    let mut summary_changed = false;
    if count > 0 && (force || old_summary.is_empty() || auto && (changed || aliases_added > 0)) {
        let slot = notes
            .slots
            .iter()
            .enumerate()
            .max_by_key(|(_, n)| **n)
            .filter(|(_, n)| **n > 0)
            .map(|(i, _)| format!("，多在{}活跃", ["凌晨", "上午", "下午", "晚上"][i]))
            .unwrap_or_default();
        let topics = if tags.is_empty() {
            String::new()
        } else {
            format!(
                "，近期常聊 {}",
                tags.iter().take(4).cloned().collect::<Vec<_>>().join("、")
            )
        };
        let label = if private {
            "私聊好友"
        } else if old_relation.is_empty() || force {
            inferred
        } else {
            old_relation
        };
        let value = format!("{label}（累计 {count} 条发言{slot}）{topics}。");
        summary_changed = old_summary != value;
        update[summary] = value.into()
    }
    if changed || aliases_added > 0 || relation_changed || summary_changed {
        let result = crate::profiles::run(db, &update)?;
        if result["ok"] != true {
            return Ok(result);
        }
    }
    let mut facts = 0;
    if valid_user(uid) {
        for (content, category) in notes.facts {
            if db.query_row("SELECT EXISTS(SELECT 1 FROM session_facts_v1 WHERE scope=? AND owner_uid=? AND content=?)",params![key,uid,content],|r|r.get::<_,bool>(0))?{continue}
            let added = crate::facts::run(
                db,
                "addFact",
                &json!({"key":key,"ownerUid":uid,"content":content,"category":category,"now":now}),
            )?;
            if added["ok"] == true && added["merged"] != true {
                facts += 1
            }
        }
    }
    Ok(
        json!({"ok":true,"mode":"rule","tagsAdded":added,"dirtyTagsRemoved":removed,"aliasesAdded":aliases_added,"jokesAdded":0,
        "factsAdded":facts,"relationsAdded":0,"relationUpdated":relation_changed,"summaryUpdated":summary_changed,"messagesUsed":n}),
    )
}

pub(super) fn single(db: &Connection, key: &str, args: &Value, now: i64) -> Result<Value> {
    let uid = crate::js::js_to_string(&args["userId"]);
    if !owner_allowed(key, &uid) && !(key.starts_with("group:") && uid.starts_with("name:")) {
        return Ok(fail("scope_mismatch"));
    }
    consolidate(db, key, &uid, now, true, args["forceOverwrite"] == true)
}
pub(super) fn sleep(db: &Connection, key: &str, input: &Value, now: i64) -> Result<Value> {
    let mut result = crate::profiles::run(
        db,
        &json!({"op":"consolidateFacts","key":key,"now":now,"canMaintainFacts":true}),
    )?;
    let mut stmt=db.prepare("SELECT user_id FROM raw_events WHERE scope=? AND is_self=0 AND user_id<>'' GROUP BY user_id ORDER BY max(created_at) DESC LIMIT 80")?;
    let users = stmt
        .query_map([key], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>>>()?;
    let mut updates = 0;
    for uid in users {
        if consolidate(db, key, &uid, now, false, false)?["updated"] == true {
            updates += 1
        }
    }
    // Retention belongs to trusted session configuration. A missing or zero
    // budget must never trim an imported conversation.
    let trimmed = match input["maxRawEvents"].as_i64().filter(|n|*n>0){
        Some(max)=> db.execute("DELETE FROM raw_events WHERE scope=?1 AND id<(SELECT id FROM raw_events WHERE scope=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",params![key,max-1])?,
        None=>0,
    };
    let index = embedding::sync(db, key, &Value::Null)?;
    result["updatedProfiles"] = updates.into();
    result["trimmedEvents"] = trimmed.into();
    result["embeddingsSynced"] = index["embedded"].clone();
    result["llmScopesProcessed"] = 0.into();
    Ok(result)
}
