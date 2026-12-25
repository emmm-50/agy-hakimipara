//! Session-local notice transitions. No contact lookup or implicit delivery.
use crate::js::{js_to_string, js_trim, js_truthy, num, num_json, safe_seq_i64};
use crate::{dispatch, ingest, speaker};
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::{json, Value};

pub(crate) fn handles(op: &str) -> bool {
    op == "notice"
}

fn id(value: &Value) -> Option<String> {
    if !value.is_string() && !value.is_number() {
        return None;
    }
    let s = js_to_string(value);
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.parse::<u64>().ok()?;
    (n <= MAX_SAFE_INTEGER as u64).then(|| n.to_string())
}

fn first(values: &[&Value]) -> Option<String> {
    id(values.iter().find(|v| !v.is_null())?)
}

fn ban(input: &mut Value, own: Option<&str>) -> Option<Value> {
    let event = &input["event"];
    let target = id(&event["user_id"])?;
    if target != "0" && Some(target.as_str()) != own {
        return None;
    }
    let seconds = num(event.get("duration"));
    if js_to_string(&event["sub_type"]).eq_ignore_ascii_case("lift_ban")
        || seconds <= 0.
        || seconds.is_nan()
    {
        input["st"]["mutedUntil"] = 0.into();
        return Some(json!({"action":"unmuted"}));
    }
    let until = num(input.get("now")) + seconds * 1000.;
    if !until.is_finite() {
        return None;
    }
    let st = &mut input["st"];
    st["mutedUntil"] = num_json(until);
    st["postMuteWaitExplicitAt"] = true.into();
    for field in [
        "pendingWakeTimer",
        "pendingWakeReason",
        "speakerWakeBatch",
        "sleepTimer",
        "replyCheckTimer",
        "proactiveTimer",
        "rateLimitRetryTimer",
        "readyWake",
    ] {
        st[field] = Value::Null;
    }
    for field in [
        "pendingWakeFirstAt",
        "pendingWakeDueAt",
        "pendingWakeDeadlineAt",
        "pendingWakeSeq",
    ] {
        st[field] = 0.into();
    }
    st["pendingWakeReasons"] = json!([]);
    Some(json!({"action":"muted","mutedUntil":st["mutedUntil"]}))
}

fn recall(input: &mut Value) -> Option<Value> {
    let mid = &input["event"]["message_id"];
    if !mid.is_number() && !mid.is_string() {
        return None;
    }
    let mid = js_to_string(mid);
    if mid.is_empty() {
        return None;
    }
    let mut result = None;
    for field in ["recentMessages", "unread"] {
        for m in input["st"][field].as_array_mut().into_iter().flatten() {
            if js_to_string(&m["messageId"]) != mid {
                continue;
            }
            result = Some(json!({"action":"recalled","seq":m["seq"]}));
            for key in ["text", "plain"] {
                m[key] = "[该消息已被撤回]".into();
            }
            m["tail"] = "".into();
            m["media"] = json!([]);
            m["forwardIds"] = json!([]);
            m["hasMedia"] = false.into();
            m["hasForward"] = false.into();
            m["quote"] = Value::Null;
            m["recalled"] = true.into();
        }
    }
    if result.is_some() {
        strip_recalled_refs(&mut input["st"]);
    }
    result
}

fn clip(text: &str) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(200).collect::<Vec<_>>())
}

fn append(input: &mut Value, mut msg: Value, wake: Option<&str>) -> Option<Value> {
    let seq = match input["st"].get("lastUnreadSeq") {
        None | Some(Value::Null) => 1,
        value => safe_seq_i64(value).filter(|&v| (0..MAX_SAFE_INTEGER as i64).contains(&v))? + 1,
    };
    let poke = msg["kind"] == "poke";
    let now = input["now"].clone();
    msg["seq"] = seq.into();
    msg["time"] = now.clone();
    msg["messageId"] = Value::Null;
    msg["plain"] = msg["text"].clone();
    msg["tail"] = msg["text"].clone();
    msg["isSelf"] = false.into();
    msg["media"] = json!([]);
    msg["forwardIds"] = json!([]);
    msg["hasMedia"] = false.into();
    msg["hasForward"] = false.into();
    let recent = num(input["context"].get("recentLimit"));
    let unread = num(input["context"].get("unreadLimit"));
    let st = &mut input["st"];
    st["lastUnreadSeq"] = seq.into();
    st["lastIncomingAt"] = now.clone();
    for field in [
        "preSleepWaitSatisfiedAt",
        "preSleepWaitObservedAt",
        "preSleepWaitAccumMs",
    ] {
        st[field] = 0.into();
    }
    if !poke {
        if js_truthy(&st["notInGroup"]) {
            st["notInGroup"] = false.into();
        }
        ingest::mention_topics(&mut st["activeTopics"], msg["text"].as_str()?, &now);
    }
    ingest::push_bounded(&mut st["recentMessages"], msg.clone(), recent, 100);
    ingest::push_bounded(&mut st["unread"], msg, unread, 30);
    let mut output = json!({"action":if poke {"poke"} else {"group_increase"},"seq":seq});
    if let Some(reason) = wake {
        let reason = if !js_truthy(&st["bootstrapSent"]) {
            st["bootstrapSent"] = true.into();
            "bootstrap"
        } else {
            reason
        };
        if reason != "poke" || js_truthy(&st["wakeConfig"]["triggers"]["poke"]) {
            output["dispatch"] = dispatch::schedule(input, Some(reason), seq);
        }
    }
    Some(output)
}

fn poke(input: &mut Value, uid: String, own: Option<&str>, group: Option<String>) -> Option<Value> {
    if Some(uid.as_str()) == own {
        return None;
    }
    let owner = id(&input["ownerQQ"]) == Some(uid.clone());
    let ignore = &input["policy"]["ignore"];
    if !owner
        && ignore
            .get("sendQQ")
            .unwrap_or(&ignore["senders"])
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| id(v).as_deref() == Some(&uid))
    {
        return None;
    }
    let e = &input["event"];
    let target = first(&[&e["target_id"], &e["targetId"]]);
    let direct = target.is_some() && target.as_deref() == own;
    let who = if direct {
        "你"
    } else {
        target.as_deref().unwrap_or("未知")
    };
    let action = if js_truthy(&e["action"]) {
        js_to_string(&e["action"])
    } else {
        "拍了拍".into()
    };
    let suffix = if js_truthy(&e["suffix"]) {
        format!(" {}", js_to_string(&e["suffix"]))
    } else {
        String::new()
    };
    let text = clip(&format!("[拍一拍] {uid} {action} {who}{suffix}"));
    let msg = json!({"kind":"poke","sender":uid,"userId":uid,"text":text,"quoteTargetIsSelf":direct,
        "isOwner":owner,"ownerLabel":if owner {format!("管理员（ownerQQ {uid}）")} else {String::new()},
        "poke":{"targetId":target,"targetIsSelf":direct,"groupId":group}});
    let wake = direct && !js_truthy(&input["paused"]) && !js_truthy(&input["muted"]);
    append(input, msg, wake.then_some("poke"))
}

fn template(text: &str, name: &str, uid: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((prefix, token)) = rest.split_once('{') {
        out.push_str(prefix);
        if token
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("name}"))
        {
            out.push_str(name);
            rest = &token[5..];
        } else if token
            .get(..3)
            .is_some_and(|s| s.eq_ignore_ascii_case("qq}"))
        {
            out.push_str(uid);
            rest = &token[3..];
        } else {
            out.push('{');
            rest = token;
        }
    }
    out.push_str(rest);
    out
}

fn welcome(input: &mut Value, own: Option<&str>, reserved: bool) -> Option<Value> {
    let e = &input["event"];
    let uid = first(&[&e["user_id"], &e["userId"]])?;
    let cfg = input["policy"]["socialV2"]
        .get("groupWelcome")
        .unwrap_or(&input["groupWelcome"]);
    if cfg["enabled"] != true
        || uid == "0"
        || Some(uid.as_str()) == own
        || js_truthy(&input["muted"])
        || input["roleState"]["mode"] == "silent"
    {
        return None;
    }
    let seconds = num(cfg.get("cooldownSec"));
    let seconds = if seconds.is_finite() {
        seconds.round().clamp(5., 3600.)
    } else {
        60.
    };
    let now = num(input.get("now"));
    if now - num(input["st"].get("lastWelcomeAt")).max(0.) < seconds * 1000. {
        return None;
    }
    let mut name = speaker::sanitize_display_name(input.get("nickname"));
    if name.is_empty() && input["canReadRecent"] == true {
        name = crate::session_tools::visible_recent(&input["st"], input["canReadUnread"] == true)
            .into_iter()
            .rev()
            .filter(|m| {
                m["isSelf"] != true && m["recalled"] != true && js_to_string(&m["userId"]) == uid
            })
            .map(|m| speaker::sanitize_display_name(m.get("sender")))
            .find(|s| !s.is_empty() && s != &uid)
            .unwrap_or_default();
    }
    if name.is_empty() {
        name = format!("QQ {uid}");
    }
    let ai = js_trim(&js_to_string(&cfg["mode"])) == "ai";
    let text = cfg["template"]
        .as_str()
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("欢迎 {name} 进群玩呀~");
    let preview = (!ai).then(|| template(&clip(text), &name, &uid));
    if let Some(text) = preview {
        if input["canGroupWelcome"] != true
            || input["canSendMessage"] != true
            || input["canAtMention"] != true
            || input["auditAllowed"] != true
            || input["send"]["auditAllowed"] == false
            || js_truthy(&input["paused"])
            || js_truthy(&input["st"]["notInGroup"])
            || crate::content_guard::sensitive(&text)
            || text.to_ascii_lowercase().contains("[cq:")
        {
            return None;
        }
        let record = format!("@{name} {text}");
        if crate::content_guard::sensitive(&record) {
            return None;
        }
        input["st"]["lastWelcomeAt"] = num_json(now);
        return Some(
            json!({"action":"template","userId":uid,"text":text,"recordText":record,
            "segments":[{"type":"at","data":{"qq":uid}},{"type":"text","data":{"text":format!(" {text}")}}]}),
        );
    }
    if !reserved || js_truthy(&input["paused"]) {
        return None;
    }
    input["st"]["lastWelcomeAt"] = num_json(now);
    let msg = json!({"sender":"系统","userId":uid,"text":format!("[新人入群] {name} ({uid}) 刚刚加入了群聊"),
         "quoteTargetIsSelf":false,"isOwner":false,"ownerLabel":""});
    append(input, msg, Some("group_increase"))
}

fn apply(input: &mut Value) -> Option<Value> {
    let (kind, peer) = input["key"].as_str()?.split_once(':')?;
    let event = &input["event"];
    let group = first(&[&event["group_id"], &event["groupId"]]);
    if ["group_id", "groupId"].iter().any(|&k| {
        !event[k].is_null() && (kind != "group" || id(&event[k]).as_deref() != Some(peer))
    }) || (kind == "group" && group.is_none())
    {
        return None;
    }
    let own = first(&[&event["self_id"], &input["selfUserId"]]);
    let reserved = input["policy"]["mode"].as_str().unwrap_or("reserved2") == "reserved2";
    match event["notice_type"].as_str()? {
        "group_ban" if group.is_some() => ban(input, own.as_deref()),
        "group_recall" if group.is_some() => recall(input),
        "friend_recall" if group.is_none() && id(&event["user_id"]).as_deref() == Some(peer) => {
            recall(input)
        }
        "group_increase" if group.is_some() => welcome(input, own.as_deref(), reserved),
        "notify" if reserved && event["sub_type"] == "poke" => {
            let uid = first(&[
                &event["sender_id"],
                &event["user_id"],
                &event["sender"]["user_id"],
            ])?;
            if group.is_none() && uid != peer {
                return None;
            }
            poke(input, uid, own.as_deref(), group)
        }
        _ => None,
    }
}

pub(crate) fn process(input: &mut Value) -> Value {
    apply(input).unwrap_or_else(|| json!({"action":"ignored"}))
}

// A host-supplied quotation may have been resolved before the recall.
// Recheck after loading this key, including on the first request after restart.
pub(crate) fn filter_recalled_quote(input: &mut Value) {
    let Some(mid) = input["quote"]
        .get("messageId")
        .or_else(|| input.get("replyToMessageId"))
        .filter(|v| !v.is_null())
        .map(js_to_string)
    else {
        return;
    };
    if !["recentMessages", "unread"].iter().any(|&k| {
        input["st"][k].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|m| m["recalled"] == true && js_to_string(&m["messageId"]) == mid)
        })
    }) {
        return;
    }
    input["quote"] = Value::Null;
    input["quoteTargetIsSelf"] = false.into();
    input["replyToMessageId"] = Value::Null;
    input["media"] = json!([]);
    input["forwardIds"] = json!([]);
    if input["normalizeEvent"] != true {
        input["textContent"] = input["turn"]["plain"]
            .as_str()
            .unwrap_or("[引用消息]")
            .into();
    }
}

pub(crate) fn strip_recalled_refs(st: &mut Value) {
    let ids: std::collections::HashSet<String> = ["recentMessages", "unread"]
        .into_iter()
        .flat_map(|k| st[k].as_array().into_iter().flatten())
        .filter(|m| m["recalled"] == true && !m["messageId"].is_null())
        .map(|m| js_to_string(&m["messageId"]))
        .collect();
    if ids.is_empty() {
        return;
    }
    for k in ["recentMessages", "unread"] {
        for m in st[k].as_array_mut().into_iter().flatten() {
            if ids.contains(&js_to_string(&m["replyToMessageId"])) {
                m["media"] = json!([]);
                m["forwardIds"] = json!([]);
                m["hasMedia"] = false.into();
                m["hasForward"] = false.into();
                m["quote"] = Value::Null;
                m["text"] = m["plain"].clone();
            }
        }
    }
}
