use super::{Flight, Output, Result};
use serde_json::Value;

pub(super) fn tool(
    mut input: Value,
    f: &mut Flight,
    db: Option<&rusqlite::Connection>,
) -> Result<Output> {
    if f.pending.is_some() {
        return Err("invalid_stage");
    }
    for field in [
        "canAtMention",
        "canAdjustAffection",
        "canSendBurst",
        "canSendPoke",
        "canReactEmoji",
        "canRecallMessage",
        "canWaitMessages",
        "canReadMyRecent",
        "canReadMessageDetail",
        "canReadImages",
        "canReadAudio",
        "canReadVideo",
        "canReadForward",
        "canSendSticker",
        "canReadStickerImage",
        "canListStickers",
        "canReadStatus",
        "canReadPrompt",
        "canReadUnread",
        "canReadRecent",
        "canMarkRead",
        "canSetWakeConfig",
        "canAppendMemory",
        "canReadMemory",
        "canUpdateMemory",
        "canRemoveMemory",
        "allowLegacyMarkAll",
    ] {
        input[field] = (f.basis[field] == true && input[field] == true).into();
    }
    for name in [
        "wake",
        "context",
        "selfUserId",
        "selfDisplayName",
        "wait",
        "clientLsMode",
    ] {
        input[name] = f.basis[name].clone();
    }

    if !input["affectionConfig"].is_object() {
        input["affectionConfig"] = f.basis["affectionConfig"].clone();
    }
    input["frozenThroughSeq"] = f.through.into();
    f.expose(&mut input["st"]);
    if input["op"] == "confirmSend" {
        return confirm_send(input, f, db);
    }
    let (mut reply, escapes) = if matches!(
        input["op"].as_str(),
        Some("waitForMessages" | "getMyRecent" | "getMessageDetail")
    ) {
        // The wait belongs to this flight, never to caller-visible or durable state.
        if let Some(wait) = f.wait.take() {
            input["st"]["activeMessageWait"] = wait;
        }
        let result = crate::wait_tool::process(&mut input);
        f.wait = input["st"]
            .as_object_mut()
            .unwrap()
            .remove("activeMessageWait");
        (result, vec![])
    } else if crate::media::permission(input["op"].as_str().unwrap_or_default()).is_some() {
        (crate::media::run(&input, &mut f.basis), vec![])
    } else if input["op"] == "adjustAffection" {
        if !f.send_plan.is_null() || input["canAdjustAffection"] != true {
            return Err("tool_denied");
        }
        (
            crate::profiles::tool_delta(db.ok_or("history_disabled")?, &input, "llm_tool")
                .map_err(|_| "history_failed")?,
            vec![],
        )
    } else if input["op"] == "getActiveMembers" {
        (
            crate::profiles::active(&input, &f.basis, db).map_err(|_| "history_failed")?,
            vec![],
        )
    } else if matches!(input["op"].as_str(), Some("socialState" | "getPrompt")) {
        if input["op"] == "socialState" && input["canReadStatus"] != true {
            return Err("tool_denied");
        }
        input["sessionRole"] = f.basis["sessionRole"].clone();
        input["contextRequest"] = serde_json::json!({"roleCard":f.basis["roleCard"]});
        crate::console::view(&mut input)
    } else if matches!(
        input["op"].as_str(),
        Some("sendPoke" | "reactEmoji" | "recallMessage")
    ) {
        if f.uncertain {
            return Err("delivery_unknown");
        }
        if !f.send_plan.is_null() {
            return Err("pending_send");
        }
        input["canSendMessage"] = input["toolSendAllowed"].clone();
        let now = input["now"].as_i64().ok_or("invalid_request")?;
        let result = crate::interaction::reserve(&mut input, &f.basis, now);
        if result["ok"] == true {
            if !crate::interaction::authorized(&input, &f.basis, &result["plan"]) {
                return Err("tool_denied");
            }
            f.send_plan = result["plan"].clone();
        }
        (result, vec![])
    } else if matches!(input["op"].as_str(), Some("sendMessage" | "sendSticker")) {
        if f.uncertain {
            return Err("delivery_unknown");
        }
        if !f.send_plan.is_null() {
            return Err("pending_send");
        }
        input["canSendMessage"] = input["toolSendAllowed"].clone();
        let now = input["now"].as_i64().ok_or("invalid_request")?;
        if input["_burst"] == true && input["canSendBurst"] != true {
            return Err("tool_denied");
        }
        let adjustment = if input["affectionDelta"].is_number() {
            if input["canAdjustAffection"] != true {
                return Err("tool_denied");
            }
            input["target"] = input["affectionTarget"].clone();
            let target = crate::profiles::tool_target(&input, input["key"].as_str().unwrap_or(""))
                .map(|t| t.0);
            Some(
                serde_json::json!({"target":target,"delta":input["affectionDelta"],"reason":input["affectionReason"],"isFriendlyBanter":input["affectionFriendlyBanter"]}),
            )
        } else {
            None
        };
        let mut result = crate::send_tool::reserve(&mut input, &mut f.basis, now);
        if result["ok"] == true && result["plan"].is_object() {
            f.send_plan = result["plan"].clone();
            // Keep the resolved user on the private flight only. A newer
            // incoming message cannot inherit an earlier pending adjustment.
            if let Some(adjustment) = adjustment {
                f.send_plan["adjustment"] = adjustment;
            }
            f.render(&input, &mut result["plan"]);
            if result["plan"]["sticker"].is_object()
                && !result["plan"]["wire"]["bubbles"]
                    .as_array()
                    .and_then(|b| b.last())
                    .and_then(Value::as_array)
                    .and_then(|b| b.last())
                    .is_some_and(|v| {
                        v["data"]["file"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("base64://"))
                    })
            {
                return Err("sticker_unavailable");
            }
        }
        (result, vec![])
    } else if matches!(
        input["op"].as_str(),
        Some("getMemory" | "updateMemory" | "removeMemory" | "clearMemory")
    ) {
        let op = input["op"].as_str().unwrap().to_owned();
        crate::memory_tools::run(&op, &mut input)
    } else if input["op"] == "appendMemory" {
        crate::session_memory::append(&mut input)
    } else {
        (crate::session_tools::process(&mut input), vec![])
    };
    if reply["ok"] == true {
        if input["op"] == "appendMemory" && input["persistFact"] == true {
            let db = db.ok_or("history_disabled")?;
            crate::facts::init(db)
                .and_then(|_| crate::facts::append(db, &input))
                .map_err(|_| "history_failed")?;
        }
        if let Some(n) = reply["readThroughSeq"].as_i64() {
            // Only an explicitly authorized additional read can grant a
            // higher cursor. Eviction or a self-only view cannot grant it.
            let read = matches!(
                input["op"].as_str(),
                Some("getUnread" | "getRecent" | "waitForMessages")
            );
            if read && input["canReadUnread"] == true {
                f.through = f.through.max(n);
            } else if read || input["op"] == "getMyRecent" {
                reply["readThroughSeq"] = n.min(f.through).into();
            }
        }
        f.marked |= input["op"] == "markRead";
        f.configured |= input["op"] == "setWakeConfig";
        reply["st"] = input["st"].take();
    }
    Ok((reply, escapes))
}

fn confirm_send(
    mut input: Value,
    f: &mut Flight,
    db: Option<&rusqlite::Connection>,
) -> Result<Output> {
    let plan = f.send_plan.take();
    if plan["interaction"].is_object() {
        let mut reply = crate::interaction::confirm(&mut input, &plan)?;
        if input["deliveryUnknown"] == true {
            f.uncertain = true;
            reply["ok"] = false.into();
            reply["error"] = "delivery_unknown".into();
        }
        if reply["sent"] == 1 && plan["interaction"]["kind"] == "sendPoke" {
            f.tool_sent = true;
        }
        reply["st"] = input["st"].take();
        return Ok((reply, vec![]));
    }
    let mut reply = crate::send_tool::confirm(&mut input, &plan, &f.basis)?;
    if input["deliveryUnknown"] == true {
        f.uncertain = true;
        reply["error"] = "delivery_unknown".into();
        reply["ok"] = false.into();
    }
    let sent = reply["sentMessages"].take();
    let ids = reply["sentMessageIds"].take();
    let sent = sent.as_array().ok_or("invalid_confirmation")?;
    let mut escapes = vec![];
    if !sent.is_empty() {
        f.tool_sent = true;
        if f.basis["canRecallMessage"] == true && input["canRecallMessage"] == true {
            let confirmed: Vec<_> = ids
                .as_array()
                .into_iter()
                .flatten()
                .filter(|id| !id.is_null())
                .collect();
            if !confirmed.is_empty() {
                reply["messageIds"] = serde_json::json!(confirmed);
            }
        }
        if let Some(change) = plan.get("adjustment") {
            if reply["ok"] == true
                && input["canAdjustAffection"] == true
                && change["target"].is_string()
            {
                for k in ["target", "reason", "delta", "isFriendlyBanter"] {
                    input[k] = change[k].clone();
                }
                // Failure to update a profile must not turn a delivered bubble
                // into a retry. Roll back only the optional profile update.
                reply["affection"] = if let Some(db) = db {
                    db.execute_batch("SAVEPOINT turn_affection")
                        .map_err(|_| "history_failed")?;
                    match crate::profiles::tool_delta(db, &input, "llm_turn") {
                        Ok(value) => {
                            db.execute_batch("RELEASE turn_affection")
                                .map_err(|_| "history_failed")?;
                            value
                        }
                        Err(_) => {
                            db.execute_batch("ROLLBACK TO turn_affection; RELEASE turn_affection")
                                .map_err(|_| "history_failed")?;
                            serde_json::json!({"ok":false,"error":"affection_store_failed"})
                        }
                    }
                } else {
                    serde_json::json!({"ok":false,"error":"history_disabled"})
                };
            } else if reply["ok"] == true {
                reply["affection"] = serde_json::json!({"ok":false,"skipped":true});
            }
        } else {
            f.record_affection(&mut input, db)?;
        }
        f.marked |= reply["markedRead"] == true;
        if let Some(db) = db {
            crate::history::record_sent_rows(db, &input, sent).map_err(|_| "history_failed")?;
        }
        let mut cuts = crate::PreviewCuts::new(&input);
        cuts.reserve(&plan.to_string());
        let records = crate::incoming::sent_rows(&input, sent, &ids, &mut cuts);
        escapes = cuts.escapes;
        let mut st = input["st"].take();
        crate::incoming::store_sent(&input, &mut st, records);
        if reply["ok"] == true && reply["markedRead"] != true {
            input.as_object_mut().unwrap().remove("autoReplyCheckMs");
            if let Some(ms) = f.basis.get("autoReplyCheckMs") {
                input["autoReplyCheckMs"] = ms.clone();
            }
            crate::session_clock::after_turn(&input, &mut st);
        }
        input["st"] = st;
    }
    reply
        .as_object_mut()
        .unwrap()
        .retain(|name, _| !matches!(name.as_str(), "sentMessages" | "sentMessageIds"));
    reply["st"] = input["st"].take();
    Ok((reply, escapes))
}
