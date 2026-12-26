//! Opt-in session snapshots on the caller's isolated connection and transaction.
//! This format is private to this backend. Never import a bridge state file.
use crate::js::{js_trim, js_truthy, num, safe_seq_i64};
use crate::sessions::initial;
use rusqlite::{params, Connection, Error, OptionalExtension, Result};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute(
        "CREATE TABLE IF NOT EXISTS session_state_v1 (
        scope TEXT PRIMARY KEY NOT NULL, state TEXT NOT NULL
    ) WITHOUT ROWID",
        [],
    )?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_resume_v1 (
        scope TEXT PRIMARY KEY, signature INTEGER NOT NULL, conversation TEXT NOT NULL
    ) WITHOUT ROWID",
    )?;
    Ok(())
}

fn check_key(key: &str) -> Result<()> {
    if !crate::history_store::valid_scope(key)
        || js_trim(key) != key
        || key.split_once(':').is_none_or(|(_, id)| {
            id.starts_with('0')
                || id
                    .parse::<u64>()
                    .map_or(true, |n| n > 9_007_199_254_740_991)
        })
    {
        return Err(Error::InvalidParameterName("key".into()));
    }
    Ok(())
}

fn tail(v: &Value, limit: usize) -> &[Value] {
    let items = v.as_array().map_or(&[][..], Vec::as_slice);
    &items[items.len().saturating_sub(limit)..]
}

// Do not persist opaque subobjects, even when supplied in a synthetic seed.
fn fields(src: &Value, keys: &[&str]) -> Value {
    let mut obj = Map::new();
    for &key in keys {
        if let Some(v) = src.get(key).filter(|v| !v.is_object() && !v.is_array()) {
            obj.insert(key.into(), v.clone());
        }
    }
    Value::Object(obj)
}

fn strings(v: &Value, max: usize) -> Value {
    Value::Array(
        tail(v, max)
            .iter()
            .filter(|s| s.is_string())
            .cloned()
            .collect(),
    )
}

pub(crate) fn wake_config(w: &Value, private: bool) -> Value {
    let mut wc = fields(
        w,
        &[
            "mode",
            "batchWindowMs",
            "directBatchWindowMs",
            "maxWakePerHour",
            "lastWakeAt",
            "wakeCount",
            "noActionCount",
            "confirmedAt",
            "confirmedBy",
        ],
    );
    let t = &w["triggers"];
    let mut triggers = fields(
        t,
        &[
            "atMention",
            "nameMention",
            "question",
            "poke",
            "anyMessage",
            "probability",
        ],
    );
    if t["keywords"].is_array() {
        triggers["keywords"] = strings(&t["keywords"], usize::MAX);
    }
    triggers["speakerIds"] = if private {
        json!([])
    } else {
        crate::wake_config::speaker_ids(&t["speakerIds"]).into()
    };
    wc["triggers"] = triggers;
    wc["infinite"] = true.into();
    wc["sleepUntil"] = Value::Null;
    wc
}

fn message(m: &Value) -> Value {
    let mut out = fields(
        m,
        &[
            "seq",
            "messageId",
            "sender",
            "userId",
            "text",
            "plain",
            "tail",
            "time",
            "kind",
            "isSelf",
            "verifiedReceipt",
            "isOwner",
            "ownerLabel",
            "hasMedia",
            "hasForward",
            "replyToMessageId",
            "quoteTargetIsSelf",
            "recalled",
            "isRecalled",
        ],
    );
    if m["isSelf"] == true {
        out["isOwner"] = false.into();
        out["ownerLabel"] = "".into();
    }
    // Only the reference survives. An excerpt may have a different authorization
    // lifetime than the stored message. No filesystem or download locators.
    if m["relatedSpeaker"].is_object() {
        out["relatedSpeaker"] = fields(&m["relatedSpeaker"], &["id", "directed"]);
    }
    if m["poke"].is_object() {
        out["poke"] = fields(&m["poke"], &["targetId", "targetIsSelf", "groupId"]);
    }
    if let Some(media) = m["media"].as_array() {
        out["media"] = Value::Array(
            media
                .iter()
                .take(8)
                .map(|a| fields(a, &["kind", "faceId", "summary", "subType"]))
                .collect(),
        );
    }
    if m["forwardIds"].is_array() {
        out["forwardIds"] = strings(&m["forwardIds"], 1000);
    }
    out
}

pub(crate) fn memories(st: &Value, out: &mut Value) {
    for (field, extra, keys) in [
        (
            "activeTopics",
            "participants",
            &["text", "lastMentionAt", "pendingQuestion"][..],
        ),
        (
            "pendingThoughts",
            "",
            &["text", "createdAt", "expiresAt", "motivation"][..],
        ),
    ] {
        out[field] = Value::Array(
            tail(&st[field], 50)
                .iter()
                .filter(|t| t.is_object())
                .map(|t| {
                    let mut item = fields(t, keys);
                    if !extra.is_empty() && t[extra].is_array() {
                        item[extra] = strings(&t[extra], 10);
                    }
                    item
                })
                .collect(),
        );
    }
    let mut impressions = Map::new();
    if let Some(map) = st["memberImpressions"].as_object() {
        let mut entries: Vec<_> = map
            .iter()
            .filter(|(k, v)| {
                v.is_object() && !matches!(k.as_str(), "__proto__" | "constructor" | "prototype")
            })
            .collect();
        if entries.len() > 50 {
            entries.sort_by_key(|(_, v)| num(v.get("lastSeenAt")) as i64);
            entries.drain(..entries.len() - 50);
        }
        for (k, v) in entries {
            let mut item = fields(v, &["lastSeenAt", "interactionCount", "updatedAt", "note"]);
            item["traits"] = strings(&v["traits"], 20);
            impressions.insert(k.clone(), item);
        }
    }
    out["memberImpressions"] = Value::Object(impressions);
    let mut activity = Map::new();
    if let Some(map) = st["speakerActivity"].as_object() {
        for (id, v) in map {
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && v.is_object() {
                activity.insert(
                    id.clone(),
                    fields(
                        v,
                        &["silent", "wakeAt", "decayUntil", "relatedAt", "focusAt"],
                    ),
                );
            }
        }
    }
    out["speakerActivity"] = Value::Object(activity);
}

fn durable(key: &str, st: &Value) -> Value {
    let mut out = fields(
        st,
        &[
            "lastWakeReason",
            "lastAiReplyAt",
            "lastPokeAt",
            "lastActionAt",
            "lastIncomingAt",
            "preSleepWaitSatisfiedAt",
            "preSleepWaitObservedAt",
            "preSleepWaitAccumMs",
            "mutedUntil",
        ],
    );
    out["wakeConfig"] = wake_config(&st["wakeConfig"], key.starts_with("private:"));
    for name in ["bootstrapSent", "postMuteWaitExplicitAt"] {
        out[name] = js_truthy(&st[name]).into();
    }
    let mut last = safe_seq_i64(st.get("lastUnreadSeq")).unwrap_or(0).max(0);
    for (name, max) in [("recentMessages", 200), ("unread", 100)] {
        let kept = tail(&st[name], max);
        for m in kept {
            last = last.max(safe_seq_i64(m.get("seq")).unwrap_or(0));
        }
        out[name] = Value::Array(kept.iter().filter(|m| m.is_object()).map(message).collect());
    }
    out["lastUnreadSeq"] = last.into();
    out["lastReadThroughSeq"] = safe_seq_i64(st.get("lastReadThroughSeq"))
        .unwrap_or(0)
        .clamp(0, last)
        .into();
    let mut shown = HashSet::new();
    out["shownContextSeqs"] = Value::Array(
        tail(&st["shownContextSeqs"], 200)
            .iter()
            .filter_map(|v| safe_seq_i64(Some(v)))
            .filter(|n| shown.insert(*n))
            .map(Value::from)
            .collect(),
    );
    for (name, max) in [
        ("wakeTimes", 200),
        ("sendTimes", 500),
        ("stickerCollectTimes", 500),
    ] {
        out[name] = Value::Array(
            tail(&st[name], max)
                .iter()
                .filter(|v| v.is_number())
                .cloned()
                .collect(),
        );
    }
    if st["contextStats"].is_object() {
        out["contextStats"] = crate::rotation::stats(&st["contextStats"]);
    }
    memories(st, &mut out);
    out
}

// Only an outgoing text clipped at its 200th JS code unit can have a split tail.
fn split_tail(msg: &Value) -> bool {
    msg["isSelf"] == true
        && msg["text"] == msg["plain"]
        && msg["text"]
            .as_str()
            .is_some_and(|s| s.encode_utf16().count() == 199)
}

pub(crate) fn save(
    db: &Connection,
    key: &str,
    st: &Value,
    tails: &[(usize, u16)],
    active: Option<&crate::staged::Flight>,
) -> Result<()> {
    check_key(key)?;
    if !st.is_object() {
        return Err(Error::InvalidParameterName("st".into()));
    }
    let mut snapshot = durable(key, st);
    // A restart cannot resume an active turn or its provisional rate reservations.
    if let Some(flight) = active {
        flight.abandon(&mut snapshot);
    }
    // Bind the unit to the retained message, not its pre-eviction position.
    if !tails.is_empty() {
        let recent = st["recentMessages"].as_array().unwrap();
        let start = recent.len().saturating_sub(200);
        let kept = snapshot["recentMessages"].as_array_mut().unwrap();
        for ((i, _), msg) in recent
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(_, m)| m.is_object())
            .zip(kept)
        {
            if let Some(&(_, unit)) = tails.iter().find(|(idx, _)| *idx == i) {
                if split_tail(msg) {
                    msg["_utf16Tail"] = unit.into();
                }
            }
        }
    }
    let state =
        serde_json::to_string(&snapshot).map_err(|e| Error::ToSqlConversionFailure(Box::new(e)))?;
    db.execute(
        "INSERT INTO session_state_v1(scope,state) VALUES(?1,?2)
        ON CONFLICT(scope) DO UPDATE SET state=excluded.state",
        params![key, state],
    )?;
    Ok(())
}

type Restored = (Value, Vec<(usize, u16)>);
pub(crate) fn load(db: &Connection, key: &str, now: i64) -> Result<Option<Restored>> {
    check_key(key)?;
    let row: Option<String> = db
        .query_row(
            "SELECT state FROM session_state_v1 WHERE scope=?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    let Some(row) = row else { return Ok(None) };
    let stored: Value = serde_json::from_str(&row).map_err(|e| {
        Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    if !stored.is_object() {
        return Err(Error::InvalidParameterName("state".into()));
    }
    // Start from a fresh state. Never restore live delivery, timer, queue or model receipts.
    let mut state = initial(&Value::Null);
    if let Value::Object(fields) = durable(key, &stored) {
        state.as_object_mut().unwrap().extend(fields);
    }
    crate::notice::strip_recalled_refs(&mut state);
    let until = num(state.get("mutedUntil"));
    if !until.is_finite() || until <= now as f64 {
        state["mutedUntil"] = 0.into();
    }
    // durable strips private metadata. Recreate collision-free markers only
    // after the next request's own text is available.
    let tails = tail(&stored["recentMessages"], 200)
        .iter()
        .filter(|m| m.is_object())
        .enumerate()
        .filter_map(|(i, m)| {
            let unit = m["_utf16Tail"].as_u64()?;
            ((0xd800..=0xdbff).contains(&unit) && split_tail(m)).then_some((i, unit as u16))
        })
        .collect();
    Ok(Some((state, tails)))
}

// Apply the caller's current wake recommendations only on a cold load.
pub(crate) fn apply_wake(st: &mut Value, wake: &Value) {
    if let Some(map) = st["speakerActivity"].as_object_mut() {
        map.retain(|id, _| wake["speakerProbabilities"].get(id).is_some());
    }
    if st["wakeConfig"]["confirmedBy"].is_null() {
        st["wakeConfig"]["confirmedBy"] = "default".into();
    }
    if !crate::wake_config::refresh(st, wake) {
        let mut defaults = crate::wake_config::default_config(wake);
        let mut old = st["wakeConfig"].take();
        if let Value::Object(tr) = old["triggers"].take() {
            defaults["triggers"].as_object_mut().unwrap().extend(tr);
        }
        if let Value::Object(mut values) = old {
            values.remove("triggers");
            defaults.as_object_mut().unwrap().extend(values);
        }
        st["wakeConfig"] = defaults;
    }
    let tr = &mut st["wakeConfig"]["triggers"];
    if tr["probability"] == 0.08
        && (wake["recommendedProbability"].is_null()
            || num(wake.get("recommendedProbability")) == 0.05)
    {
        tr["probability"] = 0.05.into();
    }
}

pub(crate) fn remove(db: &Connection, key: &str) -> Result<()> {
    check_key(key)?;
    db.execute("DELETE FROM model_resume_v1 WHERE scope=?1", [key])?;
    db.execute("DELETE FROM session_state_v1 WHERE scope=?1", [key])?;
    Ok(())
}
