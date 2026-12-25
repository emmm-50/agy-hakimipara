//! Offline reserved2 ingress. Only caller-verified quote metadata is considered.
use crate::js::{js_to_string, js_truthy, num_json, raw_number, safe_seq_i64};
use crate::{event, ingest, message, route, speaker, PreviewCuts};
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

pub(crate) fn append(input: &mut Value) -> bool {
    input["related"] = related(input);
    if !ingest::append(input) {
        return false;
    }

    // Use only the verified, stored source. A caller-supplied focus cannot
    // select another person's history or override the private-chat boundary.
    let st = &input["st"];
    let source = st["unread"].as_array().and_then(|items| items.last());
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
    let first_wake = !js_truthy(&st["bootstrapSent"]);
    input["focusId"] = Value::from(focus);
    if input.get("includeRecent").is_none() {
        input["includeRecent"] = Value::Bool(first_wake);
    }
    true
}

pub(crate) fn turn(input: &Value, stored: bool, cuts: &mut PreviewCuts<'_>) -> Value {
    if !stored || (group(input) && js_truthy(&input["muted"])) || js_truthy(&input["paused"]) {
        return Value::Null;
    }
    let st = &input["st"];
    let author = route::author(input.get("event"));
    let configured = !input["related"].is_null()
        || speaker::configured_speaker_probability(input.get("wake"), &author).is_some();
    if js_truthy(&st["bootstrapSent"]) || configured {
        return event::process(input, cuts);
    }
    let (fallback, effective, segments) = route::mentions(input);
    if group(input) && has_at_all_without_explicit_self(&segments, &effective, &fallback) {
        return Value::Null;
    }
    // Initial wake bypasses the silence judge and does not draw a speaker chance.
    event::process_routed(
        input,
        cuts,
        (
            Some("bootstrap".to_owned()),
            true,
            js_truthy(&st["postMuteWaitExplicitAt"]),
            st["speakerWakeBatch"].clone(),
        ),
    )
}

pub(crate) fn sent_records(input: &Value, turn: &Value, cuts: &mut PreviewCuts<'_>) -> Vec<Value> {
    let now = raw_number(input.get("now"));
    let sent = message::confirmed_messages(&input["turn"], &turn["result"]["direct"]);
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
            if let Some(id) = input["turn"]["sentMessageIds"]
                .get(index)
                .map(js_to_string)
                .filter(|id| !id.is_empty())
            {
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
            crate::context::record_memory(&mut st, context, crate::context::rotated(&input));
        }
    }
    if !turn.is_null() {
        if turn["reason"] == "bootstrap" {
            st["bootstrapSent"] = true.into();
        }
        if !turn["speakerWakeBatch"].is_null() {
            st["speakerWakeBatch"] = turn["speakerWakeBatch"].clone();
        }
        if js_truthy(&st["postMuteWaitExplicitAt"]) && turn["postMuteWaitExplicitAt"] == false {
            st["postMuteWaitExplicitAt"] = false.into();
        }
        if delivered && turn["outcome"]["countChanged"] == true {
            st["wakeConfig"]["noActionCount"] = turn["outcome"]["noActionCount"].clone();
        }
    }
    if !sent.is_empty() {
        if let Some(recent) = st["recentMessages"].as_array_mut() {
            recent.extend(sent);
            recent.drain(..message::recent_evictions(&input, recent.len()));
        }
        st["lastSelfSentAt"] = input["now"].clone();
        st["lastAiReplyAt"] = input["now"].clone();
        st["lastActionAt"] = input["now"].clone();
    } else if result["direct"]["kind"] == "silent" {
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
    let ids = input
        .get_mut("seenMessageIds")
        .map(Value::take)
        .filter(Value::is_array)
        .unwrap_or_else(|| Value::Array(vec![]));
    Value::Object(Map::from_iter([
        ("stored".into(), stored.into()),
        ("st".into(), st),
        ("seenMessageIds".into(), ids),
        ("related".into(), input["related"].take()),
        ("turn".into(), turn),
    ]))
}
