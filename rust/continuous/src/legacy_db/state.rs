use super::*;

pub(super) fn copy(
    name: &str,
    mut data: Value,
    db: &Connection,
    stats: &mut Stats,
    report: &mut Value,
) -> R {
    if name == "social-v2.json" {
        report["sourcePaused"] = (data["paused"] == true).into();
        let sessions = data["conversations"]
            .as_object_mut()
            .ok_or("legacy_invalid_sessions")?;
        let cold = !stats.contains_key("history") && !stats.contains_key("members");
        for (key, session) in sessions {
            if !scope(key) || !session.is_object() {
                return Err("legacy_invalid_session_scope".into());
            }
            if session
                .as_object_mut()
                .unwrap()
                .remove("agentToken")
                .is_some()
            {
                count(stats, "agentTokensDiscarded")
            }
            check_scope(key, session)?;
            for (field, max) in [
                ("recentMessages", 200),
                ("unread", 100),
                ("activeTopics", 50),
                ("pendingThoughts", 50),
                ("shownContextSeqs", 200),
                ("sendTimes", 500),
                ("wakeTimes", 200),
                ("stickerCollectTimes", 500),
            ] {
                if let Some(v) = session.get(field) {
                    if !v.is_array() || v.as_array().unwrap().len() > max {
                        return Err("legacy_invalid_session_array".into());
                    }
                }
            }
            for field in ["recentMessages", "unread"] {
                for m in session[field].as_array_mut().into_iter().flatten() {
                    check_scope(key, m)?;
                    let row = m.as_object_mut().ok_or("legacy_invalid_message")?;
                    for k in [
                        "text",
                        "plain",
                        "sender",
                        "replyText",
                        "quotedText",
                        "preview",
                        "replySender",
                    ] {
                        if let Some(value) = row.get_mut(k) {
                            redact_text(value, stats)
                        }
                    }
                    // Restore context, not authority or a receipt for a new delivery.
                    for k in ["isOwner", "ownerLabel", "verifiedReceipt"] {
                        row.remove(k);
                    }
                    for item in m["media"].as_array_mut().into_iter().flatten() {
                        if let Some(o) = item.as_object_mut() {
                            o.retain(|k, _| {
                                matches!(k.as_str(), "kind" | "faceId" | "summary" | "subType")
                            });
                        }
                    }
                    count(stats, field);
                }
            }
            for key in ["activeTopics", "pendingThoughts"] {
                for item in session[key].as_array_mut().into_iter().flatten() {
                    if item.is_string() {
                        *item = json!({"text":item})
                    }
                    if !item.is_object() {
                        return Err("legacy_invalid_session_memory".into());
                    }
                }
            }
            safe(session)?;
            if cold {
                backfill(db, key, session, stats)?;
            }
            if let Some(ids) = session["seenForwardIds"]
                .as_array()
                .filter(|v| !v.is_empty())
            {
                archive(db, stats, "forwardHistory", &json!({"scope":key,"ids":ids}))?;
            }
            if let Some(impressions) = session["memberImpressions"].as_object_mut() {
                for (target, item) in impressions.iter_mut() {
                    if matches!(target.as_str(), "__proto__" | "constructor" | "prototype")
                        || !item.is_object()
                    {
                        return Err("legacy_invalid_impression".into());
                    }
                    if item["note"].is_null() && item["summary"].is_string() {
                        item["note"] = item["summary"].take();
                    }
                    let note = text(&item["note"]);
                    if !note.is_empty() {
                        db.execute("INSERT INTO session_impressions_v1(scope,target,summary) VALUES(?,?,?)",params![key,target,note])?;
                        count(stats, "impressions");
                    }
                }
                if impressions.len() > 50 {
                    archive(
                        db,
                        stats,
                        "extendedImpressions",
                        &json!({"scope":key,"items":impressions}),
                    )?
                }
            }
            crate::session_store::save(db, key, session, &[], None)?;
            count(stats, "sessions");
        }
        return Ok(());
    }
    safe(&data)?;
    let rows = match name {
        "shared-memory.json" => data["entries"].as_array().or_else(|| data.as_array()),
        "reminders.json" => data["items"].as_array().or_else(|| data.as_array()),
        "feedback.json" => data.as_array(),
        _ => None,
    }
    .ok_or("legacy_invalid_state")?;
    for row in rows {
        match name {
            "shared-memory.json" => shared(db, row, stats)?,
            "reminders.json" => reminder(db, row, stats)?,
            "feedback.json" => {
                let key = required(row, "key")?;
                if !scope(key) {
                    archive(db, stats, "unscopedFeedback", row)?;
                    continue;
                }
                db.execute("INSERT INTO console_feedback_v1(id,scope,level,message,time) VALUES(?,?,?,?,?)",
                    params![required(row,"id")?,key,required(row,"level")?,required(row,"message")?,required(row,"time")?])?;
                count(stats, "feedback");
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

fn check_scope(key: &str, row: &Value) -> R {
    if ["key", "scope", "sessionKey"]
        .iter()
        .any(|&k| row.get(k).is_some_and(|v| v != key))
    {
        return Err("legacy_scope_mismatch".into());
    }
    Ok(())
}
fn shared(db: &Connection, row: &Value, stats: &mut Stats) -> R {
    let visibility = match text(&row["visibility"]) {
        "public" => "public",
        "owner" | "" => "owner",
        _ => return Err("legacy_invalid_visibility".into()),
    };
    let content = crate::ledger::clean(required(row, "content")?, visibility == "public");
    if content.is_empty() || crate::sensitive_text(&content) {
        return Err("legacy_invalid_shared_content".into());
    }
    let source = row["source"].as_str().unwrap_or("desktop");
    let category = row["category"].as_str().unwrap_or("note");
    let id = required(row, "id")?;
    let created = number(row, "createdAt")?;
    let updated = number(row, "updatedAt")?;
    let inserted=db.execute("INSERT INTO shared_entry_v1(id,visibility,category,content,folded,source,pinned,created,updated)
         VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(visibility,folded) DO NOTHING",
         params![id,visibility,category,content,content.to_lowercase(),source,row["pinned"]==true,created,updated])?;
    if inserted == 0 {
        return archive(db, stats, "duplicateSharedEntries", row);
    }
    if content != text(&row["content"]) {
        archive(db, stats, "normalizedSharedEntries", row)?
    }
    count(stats, "shared");
    Ok(())
}
fn reminder(db: &Connection, row: &Value, stats: &mut Stats) -> R {
    let key = required(row, "key")?;
    let id = required(row, "id")?;
    let schedule = required(row, "scheduleType")?;
    if !scope(key)
        || !matches!(schedule, "once" | "daily" | "weekdays")
        || chrono::NaiveTime::parse_from_str(required(row, "time")?, "%H:%M").is_err()
        || schedule == "once"
            && chrono::NaiveDate::parse_from_str(required(row, "date")?, "%Y-%m-%d").is_err()
        || required(row, "message")?.encode_utf16().count() > 200
    {
        return Err("legacy_invalid_reminder".into());
    }
    let mut item = json!({"enabled":false,"legacyEnabled":row["enabled"]!=false});
    for k in [
        "key",
        "id",
        "scheduleType",
        "time",
        "date",
        "message",
        "speakVoice",
        "createdBy",
        "createdAt",
        "lastTriggeredDate",
        "lastTriggeredAt",
        "triggerCount",
    ] {
        if let Some(v) = row.get(k) {
            if v.is_array() || v.is_object() {
                return Err("legacy_invalid_reminder".into());
            }
            item[k] = v.clone();
        }
    }
    db.execute(
        "INSERT INTO console_reminders_v1(scope,id,item) VALUES(?,?,?)",
        params![key, id, item.to_string()],
    )?;
    count(stats, "reminders");
    if row["enabled"] != false {
        count(stats, "remindersPaused")
    }
    Ok(())
}

// A JSON-only snapshot predates the SQLite memory engine. Seed history from
// recent messages only, never append the overlapping unread buffer twice.
fn backfill(db: &Connection, key: &str, session: &Value, stats: &mut Stats) -> R {
    for m in session["recentMessages"].as_array().into_iter().flatten() {
        let body = if text(&m["plain"]).trim().is_empty() {
            text(&m["text"])
        } else {
            text(&m["plain"])
        };
        if body.trim().is_empty() || m["recalled"] == true || m["isRecalled"] == true {
            continue;
        }
        let raw = m
            .get("userId")
            .or_else(|| m.get("senderId"))
            .map(crate::facts::uid)
            .unwrap_or_default();
        let user = if m["isSelf"] == true {
            raw.as_str()
        } else {
            key.strip_prefix("private:").unwrap_or(&raw)
        };
        let ts = m["time"]
            .as_i64()
            .or_else(|| session["lastIncomingAt"].as_i64())
            .unwrap_or_default();
        if ts <= 0 {
            count(stats, "historyWithoutTimestamp");
            continue;
        }
        crate::history_store::record(
            db,
            &json!({"scope":key,"userId":user,"nickname":m["sender"],"text":body,
            "isSelf":m["isSelf"]==true,"isDirectToBot":m["quoteTargetIsSelf"]==true,"ts":ts}),
        )?;
        count(stats, "historyBackfilled");
    }
    for topic in session["activeTopics"].as_array().into_iter().flatten() {
        let value = crate::facts::run(
            db,
            "addFact",
            &json!({"key":key,"kind":"topic","content":topic["text"],"now":topic["lastMentionAt"]}),
        )?;
        if value["ok"] == true && value["merged"] != true {
            count(stats, "topicsBackfilled")
        }
    }
    Ok(())
}
