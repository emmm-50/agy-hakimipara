//! Offline reserved2 ingress. Only caller-verified quote metadata is considered.
use crate::js::{js_to_string, js_truthy, num_json, raw_number, safe_seq_i64};
use crate::{backlog, dispatch, event, ingest, message, route, speaker, PreviewCuts};
use hakimi_bm25::trigger::{has_at_all_without_explicit_self, related_speaker, SpeakerAliasEntry};
use serde_json::{json, Map, Value};

fn group(input: &Value) -> bool {
    input["key"]
        .as_str()
        .is_some_and(|key| key.starts_with("group:"))
}

fn related(input: &Value) -> Value {
    let wake = &input["wake"];
    let Some(aliases) = wake["speakerAliases"].as_object().filter(|_| group(input)) else {
        return Value::Null;
    };
    let mut entries: Vec<_> = aliases
        .iter()
        .map(|(id, names)| SpeakerAliasEntry {
            id: id.clone(),
            probability: speaker::configured_speaker_probability(Some(wake), id),
            aliases: names
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        })
        .collect();
    // Object.keys puts canonical array indexes before the other properties.
    entries.sort_by_key(|entry| {
        entry
            .id
            .parse::<u32>()
            .ok()
            .filter(|n| n.to_string() == entry.id)
            .unwrap_or(u32::MAX)
    });

    let event = &input["event"];
    let author = route::author(Some(event));
    let quoted = input["quote"]["userId"].as_str();
    let at_ids: Vec<_> = route::mentions(input)
        .2
        .into_iter()
        .map(|seg| seg.exact)
        .collect();
    let text = match &event["message"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|seg| seg["type"] == "text")
            .map(|seg| {
                seg["data"]
                    .get("text")
                    .filter(|v| js_truthy(v))
                    .map(js_to_string)
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    };
    related_speaker(&author, quoted, &at_ids, &text, &entries).map_or(
        Value::Null,
        |hit| json!({"id":hit.id,"directed":hit.directed}),
    )
}

fn permitted(input: &Value) -> bool {
    input["enabled"] != false && input["sessionAllowed"] != false
}

pub(crate) fn paused(input: &Value) -> bool {
    js_truthy(&input["paused"]) || (group(input) && js_truthy(&input["muted"]))
}

pub(crate) fn append(input: &mut Value) -> bool {
    if !permitted(input) {
        input["related"] = Value::Null;
        return false;
    }
    input["related"] = related(input);
    if !ingest::append(input) {
        return false;
    }

    let first = !js_truthy(&input["st"]["bootstrapSent"]);
    prepare_context(input, first);
    true
}

fn prepare_context(input: &mut Value, first_wake: bool) {
    // Use only the verified, stored source. A caller-supplied focus cannot
    // select another person's history or override the private-chat boundary.
    let st = &input["st"];
    let seq = safe_seq_i64(input.get("triggerSeq"));
    let source = st["unread"].as_array().and_then(|items| {
        items
            .iter()
            .rev()
            .find(|m| safe_seq_i64(m.get("seq")) == seq)
    });
    let focus = source
        .and_then(|msg| {
            msg["relatedSpeaker"]["id"]
                .as_str()
                .or_else(|| msg["userId"].as_str())
        })
        .filter(|id| {
            group(input)
                && speaker::configured_speaker_probability(input.get("wake"), id)
                    .is_some_and(|probability| probability > 0.0)
        });
    input["focusId"] = Value::from(focus);
    if input.get("includeRecent").is_none() {
        input["includeRecent"] = Value::Bool(first_wake);
    }
}

pub(crate) fn consume_ready(
    input: &mut Value,
    session: bool,
) -> Option<(Option<String>, bool, bool, Value)> {
    let ready = &input["st"]["readyWake"];
    let key = input["key"].as_str()?;
    if !permitted(input) || paused(input) || ready["key"] != key {
        return None;
    }
    let reason = ready["reason"].as_str()?.to_owned();
    let seq = safe_seq_i64(ready.get("seq"))?;
    let private = key.starts_with("private:");
    input["st"].as_object_mut()?.remove("readyWake");
    if (session && !crate::session_clock::allowed(input, &reason))
        || (!(session && seq == 0 && matches!(reason.as_str(), "admin" | "bootstrap"))
            && !backlog::relevant(input, &reason, seq))
    {
        return None;
    }
    if session {
        crate::wake_rate::finish(input, &reason);
    }
    input["triggerSeq"] = seq.into();
    prepare_context(input, reason == "bootstrap");
    let st = &input["st"];
    let quote_self = st["unread"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|m| safe_seq_i64(m.get("seq")) == Some(seq) && m["quoteTargetIsSelf"] == true)
    });
    let direct = route::is_direct_wake(Some(&reason), private, reason == "bootstrap", quote_self);
    Some((
        Some(reason),
        direct,
        js_truthy(&st["postMuteWaitExplicitAt"]),
        st["speakerWakeBatch"].clone(),
    ))
}

fn route_stored(input: &Value, stored: bool) -> Option<(Option<String>, bool, bool, Value)> {
    if !stored || paused(input) {
        return None;
    }
    let st = &input["st"];
    let author = route::author(input.get("event"));
    let configured = !input["related"].is_null()
        || speaker::configured_speaker_probability(input.get("wake"), &author).is_some();
    if js_truthy(&st["bootstrapSent"]) || configured {
        return Some(route::decide(input));
    }
    let (fallback, effective, segments) = route::mentions(input);
    if group(input) && has_at_all_without_explicit_self(&segments, &effective, &fallback) {
        return None;
    }
    Some((
        Some("bootstrap".to_owned()),
        true,
        js_truthy(&st["postMuteWaitExplicitAt"]),
        st["speakerWakeBatch"].clone(),
    ))
}

pub(crate) fn turn(input: &Value, stored: bool, cuts: &mut PreviewCuts<'_>) -> Value {
    route_stored(input, stored).map_or(Value::Null, |route| {
        event::process_routed(input, cuts, route)
    })
}

fn apply_route(st: &mut Value, reason: Option<&str>, post_mute: bool, batch: &Value) {
    if reason == Some("bootstrap") {
        st["bootstrapSent"] = true.into();
    }
    if !batch.is_null() {
        st["speakerWakeBatch"] = batch.clone();
    }
    if js_truthy(&st["postMuteWaitExplicitAt"]) && !post_mute {
        st["postMuteWaitExplicitAt"] = false.into();
    }
}

fn enqueue(input: &mut Value, stored: bool) -> Value {
    let Some((reason, direct, post_mute, batch)) = route_stored(input, stored) else {
        return dispatch::empty("ignored");
    };
    if input["_hostEnqueue"] == true {
        if let Some(plan) = crate::repeat::observe(input, reason.as_deref()) {
            return plan;
        }
    }
    apply_route(&mut input["st"], reason.as_deref(), post_mute, &batch);
    let judge = reason
        .as_deref()
        .and_then(|s| message::judge(input, &input["turn"], s, direct));
    let seq = safe_seq_i64(input.get("triggerSeq")).unwrap_or(0);
    let mut result = if judge.as_ref().is_some_and(|v| v.blocked) {
        dispatch::empty("blocked")
    } else {
        dispatch::schedule(input, reason.as_deref(), seq)
    };
    if input["_reportJudge"] == true {
        if let Some(judge) = judge {
            result["wouldSkip"] = judge.would_skip.into();
        }
    }
    result
}

pub(crate) fn schedule(
    mut input: Value,
    db: Option<&rusqlite::Connection>,
    session: bool,
) -> rusqlite::Result<Value> {
    if input["op"] == "enqueue" {
        let stored = append(&mut input);
        if stored {
            if let Some(db) = db {
                crate::history::record_incoming(db, &input)?;
            }
        }
        let dispatch = enqueue(&mut input, stored);
        return Ok(response(input, stored, "dispatch", dispatch));
    }
    // Never consume a timer or remove queued entries before these checks.
    let mut dispatch = if !permitted(&input) || paused(&input) {
        dispatch::empty("ignored")
    } else if input["st"]["readyWake"].is_object() {
        dispatch::empty("idle")
    } else if session && input["op"] == "tick" {
        crate::session_clock::tick(&mut input)
    } else if input["op"] == "fire" {
        if session {
            crate::wake_rate::fire(&mut input)
        } else {
            backlog::fire(&mut input)
        }
    } else {
        backlog::resume(&mut input)
    };
    if session && dispatch["action"] == "ready" {
        if crate::session_clock::allowed(&input, dispatch["reason"].as_str().unwrap_or_default()) {
            crate::wake_rate::admit(&mut input, &mut dispatch);
        } else {
            dispatch = dispatch::empty("ignored");
        }
    }
    if dispatch["action"] == "ready" {
        input["st"]["readyWake"] =
            json!({"key":input["key"],"reason":dispatch["reason"],"seq":dispatch["seq"]});
    }
    let mut output = json!({});
    if input["op"] == "tick" {
        output["nextDueAt"] = crate::session_clock::next_due(&input);
    }
    output["st"] = input["st"].take();
    output["dispatch"] = dispatch;
    Ok(output)
}

pub(crate) fn sent_records(input: &Value, turn: &Value, cuts: &mut PreviewCuts<'_>) -> Vec<Value> {
    let sent = message::confirmed_messages(&input["turn"], &turn["result"]["direct"]);
    sent_rows(input, sent, &input["turn"]["sentMessageIds"], cuts)
}

pub(crate) fn sent_rows(
    input: &Value,
    sent: &[Value],
    ids: &Value,
    cuts: &mut PreviewCuts<'_>,
) -> Vec<Value> {
    let now = raw_number(input.get("now"));
    sent.iter()
        .enumerate()
        .map(|(index, value)| {
            let text = cuts.slice(&js_to_string(value), 200);
            let mut record = json!({
                "sender": "我",
                "text": text,
                "plain": text,
                "quoteTargetIsSelf": false,
                "isOwner": false,
                "ownerLabel": "",
                "isSelf": true,
                "time": num_json(now + index as f64 * 1000.0),
            });
            if let Some(id) = ids.get(index).map(js_to_string).filter(|id| !id.is_empty()) {
                if input["_verifiedReceipt"] == true
                    && id
                        .parse::<i64>()
                        .is_ok_and(|n| n != 0 && n.unsigned_abs() <= 9007199254740991)
                {
                    record["verifiedReceipt"] = true.into();
                }
                record["messageId"] = Value::String(id);
            }
            record
        })
        .collect()
}

pub(crate) fn finish(mut input: Value, stored: bool, turn: Value, sent: Vec<Value>) -> Value {
    let mut st = input["st"].take();
    let result = &turn["result"];
    let delivered = result["blocked"] == false && input["delivered"] != false;
    if delivered {
        crate::activity::apply(&input, &mut st, &turn);
        if let Some(context) = result.get("context") {
            crate::role::delivered(&input, &mut st, context["first"] == true);
            crate::context::record_memory(&mut st, context, crate::context::rotated(&input));
        }
    }
    if !turn.is_null() {
        if input["op"] != "complete" && input["op"] != "confirm" {
            apply_route(
                &mut st,
                turn["reason"].as_str(),
                js_truthy(&turn["postMuteWaitExplicitAt"]),
                &turn["speakerWakeBatch"],
            );
        }
        if delivered && turn["outcome"]["countChanged"] == true {
            st["wakeConfig"]["noActionCount"] = turn["outcome"]["noActionCount"].clone();
        }
    }
    if !sent.is_empty() {
        store_sent(&input, &mut st, sent);
    } else if message::handled_without_send(result) {
        st["lastActionAt"] = input["now"].clone();
    }
    if let Some(state) = result.get("state").filter(|_| delivered) {
        for key in ["lastReadThroughSeq", "modelSeenSeqs", "shownContextSeqs"] {
            st[key] = state[key].clone();
        }
        if result["markedCount"].as_u64().is_some_and(|n| n > 0) {
            let through = safe_seq_i64(state.get("lastReadThroughSeq")).unwrap_or(0);
            if let Some(unread) = st["unread"].as_array_mut() {
                unread.retain(|msg| safe_seq_i64(msg.get("seq")).is_none_or(|seq| seq > through));
            }
        }
    }
    if matches!(
        input["op"].as_str(),
        Some("deliver" | "complete" | "confirm")
    ) {
        return Value::Object(Map::from_iter([("st".into(), st), ("turn".into(), turn)]));
    }
    input["st"] = st;
    response(input, stored, "turn", turn)
}

fn response(mut input: Value, stored: bool, field: &str, value: Value) -> Value {
    let ids = input
        .get_mut("seenMessageIds")
        .map(Value::take)
        .filter(Value::is_array)
        .unwrap_or_else(|| Value::Array(vec![]));
    Value::Object(Map::from_iter([
        ("stored".into(), stored.into()),
        ("st".into(), input["st"].take()),
        ("seenMessageIds".into(), ids),
        ("related".into(), input["related"].take()),
        (field.into(), value),
    ]))
}

pub(crate) fn store_sent(input: &Value, st: &mut Value, sent: Vec<Value>) {
    if let Some(recent) = st["recentMessages"].as_array_mut() {
        recent.extend(sent);
        recent.drain(..message::recent_evictions(input, recent.len()));
    }
    st["lastSelfSentAt"] = input["now"].clone();
    st["lastAiReplyAt"] = input["now"].clone();
    st["lastActionAt"] = input["now"].clone();
}
