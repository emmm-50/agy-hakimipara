//! Offline reserved2 wait. The session owner validates the turn and supplies
//! its frozen settings. Only an explicit clock step can finish a pending wait.
use crate::delay::looks_like_unfinished;
use crate::js::{js_to_string, js_trim, js_truthy, num, safe_seq_i64};
use crate::{message, session_tools, view};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn fail(error: &str) -> Value {
    json!({"ok":false,"error":error})
}

fn number(v: &Value, key: &str, default: i64) -> i64 {
    let n = num(v.get(key));
    if !n.is_finite() || n == 0. {
        default
    } else {
        n.round() as i64
    }
}

fn unfinished(m: &Value) -> bool {
    ["tail", "plain", "text"]
        .iter()
        .map(|&k| &m[k])
        .find(|v| js_truthy(v))
        .is_some_and(|v| looks_like_unfinished(&js_to_string(v)))
}

fn watermark(st: &Value) -> i64 {
    message::watermark(st, &st["modelSeenSeqs"])
}

fn begin(input: &Value, now: i64, reply: bool) -> Value {
    let st = &input["st"];
    let cfg = &input["wait"];
    let min = number(cfg, "minMs", 5000).max(100);
    let max = number(cfg, "maxMs", 600_000);
    let requested =
        number(input, "timeoutMs", number(cfg, "defaultMs", 30_000)).clamp(min, max.max(min));
    let client = input["clientLsMode"] == true;
    let timeout = if client && !reply {
        requested.min(150_000)
    } else {
        requested
    };
    let sleep = number(&input["wake"], "preSleepWaitMs", 300_000).max(0);
    let sleep = if client { sleep.min(150_000) } else { sleep };
    let min_quiet = num(cfg.get("minQuietAfterNewMs"));
    let min_quiet = if min_quiet.is_finite() {
        min_quiet.max(0.) as i64
    } else {
        10_000
    };
    let max_quiet = max.min(120_000).max(min_quiet);
    let recent = if input["canReadRecent"] == true {
        session_tools::visible_recent(st, input["canReadUnread"] == true)
    } else {
        list(&st["unread"]).iter().collect()
    };
    let others = recent
        .into_iter()
        .filter(|m| m.is_object() && !js_truthy(&m["isSelf"]));
    let suggested = if others.clone().next_back().is_some_and(unfinished)
        || others
            .filter(|m| now.saturating_sub(number(m, "time", 0)) < 15_000)
            .count()
            >= 3
    {
        12_000
    } else {
        number(cfg, "defaultQuietMs", 8000)
    };
    let suggested = suggested.max(min_quiet);
    let quiet = if input["quietMs"].is_null() {
        suggested
    } else {
        number(input, "quietMs", 0)
    };
    json!({
        "turnId":input["turnId"],"key":input["key"],"start":now,"lastPoll":now,
        "reply":reply,"baseline":if reply {watermark(st)} else {number(st,"lastUnreadSeq",0)},
        "minNew":number(input,"minNewMessages",1).max(1),
        "quiet":quiet.clamp(min_quiet,max_quiet),"suggested":suggested,
        "timeout":timeout,"extended":timeout.saturating_add(max_quiet).saturating_add(5000),
        "sleep":sleep,"counts":!reply && requested>=sleep,"unread":input["canReadUnread"]==true,"recent":input["canReadRecent"]==true
    })
}

fn wait(input: &mut Value, now: i64) -> Value {
    let st = &input["st"];
    let active = &st["activeMessageWait"];
    let mut w = match input["phase"].as_str() {
        Some("begin") => {
            if !active.is_null() {
                return fail("wait_in_progress");
            }
            if input.get("purpose").is_some()
                && !matches!(input["purpose"].as_str(), Some("messages" | "reply"))
            {
                return fail("invalid_purpose");
            }
            let w = begin(input, now, input["purpose"] == "reply");
            for k in ["pendingWakeTimer", "replyCheckTimer"] {
                if js_truthy(&input["st"][k]) {
                    input["st"][k] = Value::Null;
                }
            }
            w
        }
        Some("poll" | "cancel") => {
            if active["turnId"] != input["turnId"] || active["key"] != input["key"] {
                return fail("no_active_wait");
            }
            if now < number(active, "lastPoll", 0) {
                return fail("invalid_now");
            }
            if input["phase"] == "cancel" {
                input["st"]
                    .as_object_mut()
                    .unwrap()
                    .remove("activeMessageWait");
                return json!({"ok":true,"key":input["key"],"pending":false,"cancelled":true});
            }
            active.clone()
        }
        _ => return fail("invalid_wait_phase"),
    };
    let st = &input["st"];
    let start = number(&w, "start", 0);
    let elapsed = now.saturating_sub(start);
    let baseline = number(&w, "baseline", 0);
    let reply = w["reply"] == true;
    let quiet_ms = number(&w, "quiet", 0);
    let timeout = number(&w, "timeout", 0);
    let recent = w["recent"] == true && input["canReadRecent"] == true;
    let can_unread = w["unread"] == true && input["canReadUnread"] == true;
    if !can_unread && !recent {
        return fail("tool_denied");
    }
    let unread = if can_unread { list(&st["unread"]) } else { &[] };
    let mut visible = BTreeMap::new();
    for m in unread.iter().chain(
        session_tools::visible_recent(st, can_unread)
            .into_iter()
            .filter(|_| recent),
    ) {
        if !js_truthy(&m["isSelf"]) {
            if let Some(seq) = safe_seq_i64(m.get("seq")) {
                visible.insert(seq, m);
            }
        }
    }
    // Sequence order disambiguates same-ms arrivals. A delayed poll can
    // reconstruct the quiet interval from the actual incoming timestamps.
    let after = visible.iter().filter(|(seq, _)| **seq > baseline);
    let arrival_time = |m: &Value| number(m, "time", now).clamp(start, now);
    let arrived = if reply {
        after.clone().next().is_some()
    } else {
        after
            .clone()
            .nth((number(&w, "minNew", 1).max(1) - 1) as usize)
            .is_some_and(|(_, m)| arrival_time(m) - start < timeout)
    };
    let last_at = if reply {
        let incoming = visible
            .values()
            .next_back()
            .map_or(0, |m| number(m, "time", number(st, "lastIncomingAt", 0)));
        if incoming > 0 {
            incoming.min(now)
        } else {
            start
        }
    } else {
        after.last().map_or(start, |(_, m)| arrival_time(m))
    };
    let silent = now.saturating_sub(last_at);
    let quiet = (reply || arrived && quiet_ms > 0) && silent >= quiet_ms;
    let budget = if !reply && arrived {
        number(&w, "extended", timeout)
    } else {
        timeout
    };
    let remaining = if reply || arrived {
        (quiet_ms - silent).min(budget - elapsed)
    } else {
        budget - elapsed
    };
    if remaining > 0 {
        w["lastPoll"] = now.into();
        input["st"]["activeMessageWait"] = w;
        return json!({"ok":true,"key":input["key"],"pending":true,"waitedMs":elapsed,"remainingMs":remaining});
    }
    let floor = baseline.min(watermark(st));
    let cap = number(&input["context"], "unreadLimit", 30).clamp(12, 50) as usize;
    let mut pending = visible
        .iter()
        .filter(|(seq, _)| **seq > floor && (reply || arrived))
        .map(|(_, m)| *m);
    let batch: Vec<_> = pending.by_ref().take(cap).collect();
    let partial = pending.next().is_some();
    let tail = batch.last().copied().or_else(|| {
        if reply {
            visible.values().next_back().copied()
        } else {
            None
        }
    });
    let incomplete = tail.is_some_and(unfinished);
    let messages: Vec<_> = batch.iter().map(|m| view::compact(m, now)).collect();
    let sleep = number(&w, "sleep", 0);
    let satisfied = !reply
        && if arrived {
            quiet && silent >= sleep
        } else {
            elapsed >= sleep - 1000
        };
    let mut out = json!({
        "ok":true,"key":input["key"],"pending":false,"purpose":if reply {"reply"} else {"messages"},
        "arrived":arrived,"quiet":quiet,"quietMs":quiet_ms,"suggestedQuietMs":w["suggested"],
        "speakerLikelyDone":quiet,"lastMessageUnfinished":incomplete,
        "timeout":if reply {!quiet} else {!arrived || quiet_ms>0 && !quiet && elapsed>=timeout},
        "waitedMs":elapsed,"preSleepWaitSatisfied":satisfied,"preSleepWaitObserved":false,
        "unreadCount":unread.len()
    });
    if partial {
        out["partial"] = true.into();
    }
    let st = &mut input["st"];
    st.as_object_mut().unwrap().remove("activeMessageWait");
    if !reply {
        // Short waits never add together. Ingest resets observation stamps.
        st["preSleepWaitAccumMs"] = 0.into();
        if satisfied {
            st["preSleepWaitSatisfiedAt"] = now.into();
            st["preSleepWaitObservedAt"] = 0.into();
        } else if arrived && w["counts"] == true {
            st["preSleepWaitObservedAt"] = now.into();
        }
        out["preSleepWaitObserved"] = js_truthy(&st["preSleepWaitObservedAt"]).into();
        out["countsAsObservation"] = w["counts"].clone();
        out["preSleepWaitMs"] = sleep.into();
    }
    out["readThroughSeq"] = if can_unread {
        session_tools::note(st, &messages).into()
    } else {
        input["frozenThroughSeq"].clone()
    };
    out["newMessages"] = messages.into();
    if !reply && can_unread {
        let blocked =
            session_tools::wait_error(&input["st"], &Value::Null, &input["wake"], now).is_some();
        let incoming = number(&input["st"], "lastIncomingAt", 0);
        let age = if incoming > 0 {
            now.saturating_sub(incoming)
        } else {
            0
        };
        let left = if blocked {
            sleep.saturating_sub(age).max(0)
        } else {
            0
        };
        out["canSleepNow"] = (!blocked).into();
        out["preSleepWaitRemainingMs"] = left.into();
        out["hint"]=if blocked {
            format!("还不能收尾：还需约 {} 秒没有新消息。请用 qq_wait_for_messages(timeoutMs={sleep}) 一次等满，短等待不累计。",left.saturating_add(999)/1000)
        } else {
            "现在可以直接收尾：qq_mark_read(throughSeq=已读水位) 或 qq_set_wake_config(throughSeq=已读水位, config=…)。不用再等一轮。".to_owned()
        }.into();
    }
    out
}

fn my_recent(input: &Value, now: i64) -> Value {
    let st = &input["st"];
    let limit = number(input, "limit", 10).clamp(1, 50) as usize;
    let mut mine: Vec<_> = session_tools::visible_recent(st, input["canReadUnread"] == true)
        .into_iter()
        .rev()
        .filter(|m| js_truthy(&m["isSelf"]))
        .take(limit)
        .map(|m| {
            let mut v = view::compact(m, now);
            if let Some(map) = v.as_object_mut() {
                map.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "messageId"
                            | "sender"
                            | "text"
                            | "plain"
                            | "tail"
                            | "time"
                            | "isSelf"
                            | "seq"
                            | "userId"
                    )
                });
            }
            v
        })
        .collect();
    mine.reverse();
    json!({"ok":true,"key":input["key"],"messages":mine,"readThroughSeq":watermark(st)})
}

fn detail(input: &Value) -> Value {
    if input["canReadRecent"] != true {
        return fail("tool_denied");
    }
    let id = if input["messageId"].is_null() {
        String::new()
    } else {
        js_to_string(&input["messageId"])
    };
    let id = js_trim(&id);
    if id.is_empty() {
        return fail("invalid_message_id");
    }
    let st = &input["st"];
    let matches_id = |m: &Value, k: &str| {
        m["recalled"] != true
            && m["isRecalled"] != true
            && !m[k].is_null()
            && js_to_string(&m[k]) == id
    };
    let visible = session_tools::visible_recent(st, input["canReadUnread"] == true);
    let found = visible
        .iter()
        .find(|m| matches_id(m, "seq"))
        .or_else(|| visible.iter().find(|m| matches_id(m, "messageId")));
    let info=found.map(|m|{
        let text=["text","plain"].iter().map(|&k|&m[k]).find(|v|js_truthy(v)).map(js_to_string).unwrap_or_default();
        let units:Vec<_>=text.encode_utf16().take(200).collect();
        json!({"sender":m["sender"],"text":String::from_utf16_lossy(&units),"textTruncated":units.len()>=200,
               "userId":m["userId"],"messageId":m["messageId"],"seq":m["seq"],"forwardIds":if input["canReadForward"]==true{m["forwardIds"].clone()}else{json!([])},"hasForward":input["canReadForward"]==true&&m["forwardIds"].as_array().is_some_and(|a|!a.is_empty())})
    });
    json!({"ok":true,"key":input["key"],"messageId":id,"info":info})
}

pub(crate) fn process(input: &mut Value) -> Value {
    let Some(now) = safe_seq_i64(input.get("now")).filter(|n| *n >= 0) else {
        return fail("invalid_now");
    };
    match input["op"].as_str() {
        Some("waitForMessages")
            if input["canWaitMessages"] == true
                && (input["phase"] == "cancel"
                    || input["canReadUnread"] == true
                    || input["canReadRecent"] == true) =>
        {
            wait(input, now)
        }
        Some("getMyRecent") if input["canReadMyRecent"] == true => my_recent(input, now),
        Some("getMessageDetail") if input["canReadMessageDetail"] == true => detail(input),
        _ => fail("tool_denied"),
    }
}
