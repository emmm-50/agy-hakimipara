//! Opt-in wire projection only. Keep the complete result for state commits.
use serde_json::{json, Value};

fn pick(src: &Value, names: &[&str]) -> Value {
    Value::Object(
        names
            .iter()
            .filter_map(|&name| src.get(name).map(|v| (name.to_owned(), v.clone())))
            .collect(),
    )
}

pub(crate) fn compact(output: &Value) -> Value {
    if output.get("error").is_some() || !output["st"].is_object() {
        return output.clone();
    }
    let mut reply = pick(
        output,
        &[
            "key",
            "stored",
            "related",
            "dispatch",
            "nextDueAt",
            "action",
            "seq",
            "mutedUntil",
            "userId",
            "text",
            "turnId",
            "status",
            "expiresAt",
            "rotationReason",
        ],
    );
    let st = &output["st"];
    let turn = &output["turn"];
    let result = &turn["result"];
    let snapshot = &result["snapshot"];
    let packet = &snapshot["packet"];

    // The snapshot cursor is what was offered. The stored cursor is what
    // was acknowledged, including partial sends and undelivered prompts.
    let mut receipt = pick(st, &["lastUnreadSeq", "lastReadThroughSeq"]);
    receipt["unreadCount"] = json!(st["unread"].as_array().map_or(0, Vec::len));
    if let Some(count) = result.get("markedCount") {
        receipt["markedCount"] = count.clone();
    }
    for field in ["readThroughSeq", "includedUnreadCount", "partial"] {
        if let Some(value) = packet.get(field) {
            receipt[field] = value.clone();
        }
    }
    reply["receipt"] = receipt;

    if turn.is_object() {
        let mut decision = pick(turn, &["reason", "isDirect", "plan", "outcome", "usage"]);
        if result.is_object() {
            if let Some(audit) = result["context"].get("audit") {
                decision["audit"] = audit.clone();
            }
            decision["blocked"] = result["blocked"].clone();
            if let Some(plan) = result.get("sendPlan") {
                decision["sendPlan"] = plan.clone();
            }
            // Proposed messages do not imply a send. Only outcome.turnReplied
            // reports the turn outcome; it may also reflect a tool reply.
            decision["direct"] = if result["direct"].is_object() {
                pick(&result["direct"], &["kind", "messages"])
            } else {
                Value::Null
            };
            if let Some(body) = result["context"]
                .get("text")
                .or_else(|| snapshot.get("text"))
            {
                decision["text"] = body.clone();
            }
        }
        reply["turn"] = decision;
    } else if output.get("turn").is_some() {
        reply["turn"] = Value::Null;
    }
    reply
}
