//! Pure continuous offline event-chain orchestration.

use serde_json::{Map, Value};

pub(crate) fn build_turn(input: &Value, reason: &str, is_direct: bool) -> Value {
    let src = input.get("turn").and_then(Value::as_object);
    let events = src.and_then(|o| o.get("events")).filter(|v| v.is_array());
    let mut map = Map::new();
    if let Some(src) = src {
        for (k, v) in src {
            let skip = k == "events"
                || k == "reason"
                || k == "isDirect"
                || (events.is_some() && (k == "completed" || k == "finalText"));
            if !skip {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    map.insert("reason".to_owned(), Value::String(reason.to_owned()));
    map.insert("isDirect".to_owned(), Value::Bool(is_direct));
    if let Some(ev) = events {
        let (completed, final_text) = crate::stream::collect(ev);
        map.insert("completed".to_owned(), Value::Bool(completed));
        map.insert("finalText".to_owned(), Value::String(final_text));
    }
    Value::Object(map)
}

/// Processes a single queued event turn by composing route, stream, message, delay, and finish.
pub(crate) fn process(input: &Value, cuts: &mut crate::PreviewCuts<'_>) -> Value {
    process_routed(input, cuts, crate::route::decide(input))
}

pub(crate) fn process_routed(
    input: &Value,
    cuts: &mut crate::PreviewCuts<'_>,
    (reason, is_direct, post_mute_wait_explicit_at, speaker_wake_batch): (
        Option<String>,
        bool,
        bool,
        Value,
    ),
) -> Value {
    let (reason_val, plan, result, outcome) = match reason {
        None => (Value::Null, Value::Null, Value::Null, Value::Null),
        Some(reason) => {
            let turn = build_turn(input, &reason, is_direct);
            let result = crate::message::process_with_turn(input, &turn, cuts);
            let blocked = result.get("blocked").and_then(Value::as_bool) == Some(true);
            let (plan, outcome) = if blocked {
                (Value::Null, Value::Null)
            } else {
                let outcome = if input["delivered"] == false {
                    Value::Null
                } else {
                    crate::finish::plan(input, &turn, &result)
                };
                (crate::delay::plan(input, &reason), outcome)
            };
            (Value::String(reason), plan, result, outcome)
        }
    };

    let mut output = Value::Object(Map::from_iter([
        ("reason".to_owned(), reason_val),
        ("isDirect".to_owned(), Value::Bool(is_direct)),
        (
            "postMuteWaitExplicitAt".to_owned(),
            Value::Bool(post_mute_wait_explicit_at),
        ),
        ("speakerWakeBatch".to_owned(), speaker_wake_batch),
        ("plan".to_owned(), plan),
        ("result".to_owned(), result),
        ("outcome".to_owned(), outcome),
    ]));
    if input["turn"]["usage"].is_object() {
        output["usage"] = crate::audit::usage(&input["turn"]["usage"], &input["turn"]["model"]);
    }
    output
}
