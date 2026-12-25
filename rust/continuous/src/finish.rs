//! Pure reserved2 turn-finish outcome planning delegated to `hakimi_bm25::outcome`.
use crate::js::{js_truthy, num, num_json};
use hakimi_bm25::outcome::{plan_turn_outcome, TurnOutcomeInput};
use serde_json::{json, Value};

pub fn plan(input: &Value, turn: &Value, result: &Value) -> Value {
    let key = input.get("key").and_then(Value::as_str).unwrap_or("");
    let st = &input["st"];

    let send_tool_succeeded = turn.get("sendToolSucceeded").is_some_and(js_truthy);
    let is_silent_turn = turn.get("isSilentTurn").is_some_and(js_truthy);
    let completed = turn["completed"] == true;

    let direct_kind = result
        .get("direct")
        .and_then(|d| d.get("kind"))
        .and_then(Value::as_str);
    let direct_replied = direct_kind == Some("reply") && turn.get("sent").is_some_and(js_truthy);
    let direct_handled = direct_kind == Some("silent") || direct_replied;

    let turn_start = num(turn.get("turnStart"));
    let last_action_at = num(st.get("lastActionAt"));
    let last_ai_reply_at = num(st.get("lastAiReplyAt"));
    let no_action_count = num(st["wakeConfig"].get("noActionCount"));
    let no_action_limit = num(input["wake"].get("noActionLimit"));
    let now = num(input.get("now"));

    let Some(outcome) = plan_turn_outcome(&TurnOutcomeInput {
        current_mode: "reserved2",
        key,
        is_silent_turn,
        completed,
        turn_start,
        send_tool_succeeded,
        direct_handled,
        direct_replied,
        last_action_at,
        last_ai_reply_at,
        no_action_count,
        no_action_limit,
        now,
    }) else {
        return Value::Null;
    };

    json!({
        "countChanged": outcome.count_changed,
        "noActionCount": num_json(outcome.no_action_count),
        "resetWakeConfig": outcome.reset_wake_config,
        "turnReplied": outcome.turn_replied,
        "latencyMs": num_json(outcome.latency_ms),
    })
}
