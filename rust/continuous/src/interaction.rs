//! Session-scoped interactions. A reservation consumes budget, never
//! acknowledges messages or claims success before a matching receipt.
use crate::{
    incoming,
    js::{js_to_string, js_trim, js_truthy, safe_seq_i64},
    outbound, session_tools,
};
use serde_json::{json, Value};
use std::{collections::hash_map::RandomState, hash::BuildHasher};

pub(crate) fn permission(op: &str) -> Option<&'static str> {
    Some(match op {
        "sendPoke" => "canSendPoke",
        "reactEmoji" => "canReactEmoji",
        "recallMessage" => "canRecallMessage",
        _ => return None,
    })
}

fn identifier(value: &Value, signed: bool) -> Option<String> {
    if !value.is_string() && safe_seq_i64(Some(value)).is_none() {
        return None;
    }
    let s = js_to_string(value);
    let raw = js_trim(&s);
    let digits = if signed {
        raw.strip_prefix('-').unwrap_or(raw)
    } else {
        raw
    };
    if digits.is_empty()
        || digits.starts_with('0')
        || digits.len() > 20
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(raw.into())
}

fn live(row: &Value) -> bool {
    row["recalled"] != true && row["isRecalled"] != true
}

fn target(
    input: &Value,
    basis: &Value,
    kind: &str,
    args: &Value,
    resolve_seq: bool,
) -> Option<Value> {
    let grant = |k: &str| input[k] == true && basis[k] == true;
    if !grant(permission(kind)?)
        || !grant("canSendMessage")
        || input["auditAllowed"] != true
        || basis["send"]["auditAllowed"] == false
        || input["send"]["auditAllowed"] == false
        || input["enabled"] == false
        || input["sessionAllowed"] == false
        || incoming::paused(input)
        || input["roleState"]["mode"] == "silent"
        || js_truthy(&input["st"]["notInGroup"])
        || input["policy"]["mode"].as_str().unwrap_or("reserved2") != "reserved2"
    {
        return None;
    }
    let (scope, peer) = input["key"].as_str()?.split_once(':')?;
    if !matches!(scope, "group" | "private") {
        return None;
    }
    let can_unread = grant("canReadUnread");
    let can_recent = grant("canReadRecent");
    let st = &input["st"];
    let rows = session_tools::visible_recent(st, can_unread);
    if kind == "sendPoke" {
        let user = if scope == "private" && args["targetUserId"].is_null() {
            peer.into()
        } else {
            identifier(&args["targetUserId"], false)?
        };
        if user == js_to_string(&input["selfUserId"])
            || user == js_to_string(&basis["selfUserId"])
            || scope == "private" && user != peer
            || scope == "group"
                && (!can_recent
                    || !rows.iter().any(|m| {
                        live(m)
                            && m["isSelf"] != true
                            && m["sender"] != "系统"
                            && m["kind"] != "poke"
                            && js_to_string(&m["userId"]) == user
                    }))
        {
            return None;
        }
        return Some(json!({"kind":kind,"targetUserId":user}));
    }
    let recall = kind == "recallMessage";
    if recall && !can_recent && !grant("canReadMyRecent") {
        return None;
    }
    let reference = identifier(&args["messageId"], true)?;
    let mut visible: Vec<&Value> = rows
        .into_iter()
        .filter(|m| {
            live(m)
                && if recall {
                    m["isSelf"] == true && m["verifiedReceipt"] == true
                } else {
                    can_recent
                }
        })
        .collect();
    if can_unread && !recall {
        visible.extend(
            st["unread"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| live(m)),
        );
    }
    let found = visible
        .iter()
        .find(|m| {
            resolve_seq && m["messageId"] != Value::Null && js_to_string(&m["seq"]) == reference
        })
        .or_else(|| {
            visible
                .iter()
                .find(|m| js_to_string(&m["messageId"]) == reference)
        })?;
    let mid = identifier(&found["messageId"], true)?;
    let mut action = json!({"kind":kind,"messageId":mid});
    if !recall {
        let emoji = identifier(&args["emojiId"], false)?;
        if args.get("set").is_some_and(|v| !v.is_boolean()) {
            return None;
        }
        action["emojiId"] = emoji.into();
        action["set"] = (args["set"] != false).into();
    }
    Some(action)
}

pub(crate) fn authorized(input: &Value, basis: &Value, plan: &Value) -> bool {
    let a = &plan["interaction"];
    a["kind"]
        .as_str()
        .and_then(|op| target(input, basis, op, a, false))
        .is_some_and(|current| current == *a)
}

pub(crate) fn reserve(input: &mut Value, basis: &Value, now: i64) -> Value {
    let op = input["op"].as_str().unwrap_or_default().to_owned();
    let fail = |status: i64, error: &str| json!({"ok":false,"status":status,"error":error});
    let Some(action) = target(input, basis, &op, input, true) else {
        return fail(403, "interaction_denied");
    };
    if op == "sendPoke"
        && input["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("group:"))
    {
        let seconds = |v: &Value| {
            v.as_f64()
                .filter(|n| n.is_finite())
                .unwrap_or(60.)
                .round()
                .clamp(0., 3600.) as i64
        };
        let old = seconds(&basis["pokeCooldownSec"]);
        let current = input
            .get("pokeCooldownSec")
            .or_else(|| input["policy"]["botPermissions"]["limits"].get("pokeCooldownSec"))
            .map(seconds)
            .unwrap_or(old);
        if input["st"]["lastPokeAt"]
            .as_i64()
            .is_some_and(|t| now.saturating_sub(t) < old.max(current) * 1000)
        {
            return fail(429, "poke_cooldown");
        }
    }
    if op != "recallMessage" {
        let times = input["st"]["sendTimes"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        for send in [&basis["send"], &input["send"]] {
            if outbound::remaining(times, now, &send["maxSendPerMinute"], 60_000.) < 1.
                || outbound::remaining(times, now, &send["maxSendPerHour"], 3_600_000.) < 1.
            {
                return fail(429, "rate_limited");
            }
        }
        outbound::charge(&mut input["st"], now, 1);
    }
    if op == "sendPoke"
        && input["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("group:"))
    {
        input["st"]["lastPokeAt"] = now.into();
    }
    let id = format!(
        "{:016x}",
        RandomState::new().hash_one((&input["turnId"], now, op))
    );
    json!({"ok":true,"plan":{"sendId":id,"now":now,"messages":[],"interaction":action}})
}

pub(crate) fn rollback(st: &mut Value, plan: &Value) {
    if matches!(
        plan["interaction"]["kind"].as_str(),
        Some("sendPoke" | "reactEmoji")
    ) {
        if let Some(times) = st["sendTimes"].as_array_mut() {
            if let Some(i) = times.iter().rposition(|t| *t == plan["now"]) {
                times.remove(i);
            }
        }
    }
}

pub(crate) fn confirm(input: &mut Value, plan: &Value) -> Result<Value, &'static str> {
    const INVALID: &str = "invalid_confirmation";
    let a = &plan["interaction"];
    let kind = a["kind"]
        .as_str()
        .filter(|k| permission(k).is_some())
        .ok_or(INVALID)?;
    let now = safe_seq_i64(input.get("now")).ok_or(INVALID)?;
    if !plan["sendId"].is_string()
        || input["sendId"] != plan["sendId"]
        || now < plan["now"].as_i64().ok_or(INVALID)?
        || input.get("sentMessages").is_some()
        || input.get("sentMessageIds").is_some()
    {
        return Err(INVALID);
    }
    if input["deliveryUnknown"] == true {
        if input["sent"] == true {
            return Err(INVALID);
        }
        // An uncertain delivery may have consumed its rate slot.
        return Ok(json!({"ok":false,"sent":0,"failed":1,"error":"delivery_unknown"}));
    }
    if !input["sent"].as_bool().ok_or(INVALID)? {
        rollback(&mut input["st"], plan);
        return Ok(json!({"ok":false,"sent":0,"failed":1,"error":"interaction_failed"}));
    }
    let mut out = json!({"ok":true,"sent":1,"failed":0});
    input["st"]["lastActionAt"] = now.into();
    if kind != "recallMessage" && input["st"]["wakeConfig"].is_object() {
        input["st"]["wakeConfig"]["noActionCount"] = 0.into();
    }
    match kind {
        "sendPoke" => {
            let (scope, peer) = input["key"]
                .as_str()
                .and_then(|k| k.split_once(':'))
                .ok_or(INVALID)?;
            let user = a["targetUserId"].as_str().ok_or(INVALID)?;
            let group = (scope == "group").then_some(peer);
            let text = if group.is_some() {
                format!("[拍一拍] 我拍了拍 {user}")
            } else {
                "[拍一拍] 我拍了拍你".into()
            };
            let row = json!({"messageId":null,"sender":"我","text":text,"plain":text,"tail":text,"kind":"poke","quoteTargetIsSelf":false,
                "isOwner":false,"ownerLabel":"","isSelf":true,"media":[],"hasMedia":false,"forwardIds":[],"hasForward":false,
                "poke":{"targetId":user,"targetIsSelf":false,"groupId":group},"time":now});
            out["kind"] = scope.into();
            out["targetUserId"] = user.into();
            let mut st = input["st"].take();
            incoming::store_sent(input, &mut st, vec![row]);
            for k in [
                "preSleepWaitSatisfiedAt",
                "preSleepWaitObservedAt",
                "preSleepWaitAccumMs",
            ] {
                st[k] = 0.into();
            }
            input["st"] = st;
        }
        "reactEmoji" => {
            for field in ["messageId", "emojiId", "set"] {
                out[field] = a[field].clone();
            }
        }
        "recallMessage" => {
            for m in input["st"]["recentMessages"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if m["isSelf"] == true
                    && m["verifiedReceipt"] == true
                    && js_to_string(&m["messageId"]) == a["messageId"]
                {
                    m["recalled"] = true.into();
                    for k in ["text", "plain", "tail"] {
                        m[k] = "[已撤回]".into();
                    }
                    m["media"] = json!([]);
                    m["forwardIds"] = json!([]);
                    m["hasMedia"] = false.into();
                    m["hasForward"] = false.into();
                }
            }
            crate::notice::strip_recalled_refs(&mut input["st"]);
            out["messageId"] = a["messageId"].clone();
            out["recalled"] = true.into();
        }
        _ => return Err(INVALID),
    }
    Ok(out)
}
