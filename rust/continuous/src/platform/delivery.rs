use super::*;

/// No retry after uncertain delivery. Only an explicit failure of an
/// optional forward permits the already-approved ordinary fallback.
pub(super) enum Receipt {
    Accepted(Value),
    Rejected,
    Unavailable,
    Unknown,
}

pub(super) fn receipt(reply: &Value) -> Receipt {
    let code = reply["retcode"].as_i64();
    if reply["status"] == "failed" || code.is_some_and(|n| n != 0 && n != 1) {
        return Receipt::Rejected;
    }
    if !matches!(reply["status"].as_str(), Some("ok" | "async")) && !matches!(code, Some(0 | 1)) {
        return Receipt::Unknown;
    }
    Receipt::Accepted(reply["data"].clone())
}

fn message_id(data: &Value) -> Value {
    let id = &data["message_id"];
    if id.is_number() || id.is_string() {
        id.clone()
    } else {
        Value::Null
    }
}

pub(super) struct Call {
    pub packet: Value,
    pub deadline: Instant,
    pub cancel: Cancel,
    pub reply: mpsc::SyncSender<Receipt>,
}

// A login response is identity evidence only for a completed call. An
// asynchronous acknowledgement cannot authorize a following operation.
pub(super) fn login_verified(expected: u64, reply: &Value) -> bool {
    (reply["status"] == "ok" || reply["retcode"] == 0)
        && reply.get("status").is_none_or(|s| s == "ok")
        && reply.get("retcode").is_none_or(|code| code == 0)
        && account_id(&reply["data"]["user_id"]) == Some(expected)
        && reply["data"]
            .get("self_id")
            .is_none_or(|id| account_id(id) == Some(expected))
}

fn http_call(
    owner: &Shared,
    agent: &ureq::Agent,
    base: &str,
    action: &str,
    params: &Value,
    timeout: Duration,
) -> Option<Value> {
    if timeout.is_zero() || owner.stopped() {
        return None;
    }
    let mut req = agent
        .post(format!("{base}/{action}"))
        .config()
        .timeout_global(Some(timeout))
        .build();
    if let Some(auth) = &owner.auth {
        req = req.header("Authorization", auth.as_str())
    }
    let mut response = req
        .header("Content-Type", "application/json")
        .send(params.to_string().as_bytes())
        .ok()?;
    if !response.status().is_success() || !owner.header_matches(response.headers()) {
        return None;
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
        .ok()?;
    let frame = serde_json::from_slice(&bytes).ok()?;
    owner.matches_account(&frame).then_some(frame)
}

// HTTP has no registered session. Verify each fallback on the same bound
// origin and agent, without recursively selecting a WS peer or resetting
// the timeout. A failed check has issued no action, so must not trigger an
// alternate delivery attempt (e.g. sending a failed forward as plain text).
pub(super) fn http(
    owner: &Shared,
    cancel: &Cancel,
    base: &str,
    action: &str,
    params: &Value,
    timeout: Duration,
) -> Receipt {
    let cfg = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .build();
    let agent = ureq::Agent::new_with_config(cfg);
    let deadline = Instant::now() + timeout.min(Duration::from_secs(3));
    let call = |name: &str, args: &Value| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || cancel.load(Ordering::Acquire) || owner.stopped() {
            return None;
        }
        let limit = if name == "get_login_info" {
            remaining.min(Duration::from_millis(1800))
        } else {
            remaining
        };
        http_call(owner, &agent, base, name, args, limit)
    };
    if let Some(expected) = owner.expected_id.filter(|_| action != "get_login_info") {
        if !call("get_login_info", &json!({})).is_some_and(|v| login_verified(expected, &v)) {
            return Receipt::Unavailable;
        }
    }
    let Some(frame) = call(action, params) else {
        return Receipt::Unknown;
    };
    if action == "get_login_info"
        && owner
            .expected_id
            .is_some_and(|id| !login_verified(id, &frame))
    {
        return Receipt::Unavailable;
    }
    receipt(&frame)
}

pub(super) fn request(owner: &Shared, cancel: &Cancel, action: &str, params: Value) -> Receipt {
    let timeout = if action.starts_with("get_") {
        owner.timeout.min(Duration::from_millis(1800))
    } else if matches!(
        action,
        "send_poke" | "group_poke" | "set_msg_emoji_like" | "delete_msg"
    ) {
        owner.timeout.min(Duration::from_secs(15))
    } else {
        owner.timeout
    };
    if owner.stopped() || cancel.load(Ordering::Acquire) {
        return Receipt::Unknown;
    }
    let peer = owner
        .peers
        .lock()
        .ok()
        .and_then(|p| p.last_key_value().map(|(_, tx)| tx.clone()));
    let Some(peer) = peer else {
        return owner.http.as_ref().map_or(Receipt::Unavailable, |base| {
            http(owner, cancel, base, action, &params, timeout)
        });
    };
    let (reply, rx) = mpsc::sync_channel(1);
    let deadline = Instant::now() + timeout;
    let packet = json!({"action":action,"params":params,"echo":format!("ob-{}-{}",std::process::id(),owner.next())});
    let call = Call {
        packet,
        deadline,
        cancel: cancel.clone(),
        reply,
    };
    if peer.try_send(call).is_err() {
        return Receipt::Unavailable;
    }
    while !owner.stopped() && !cancel.load(Ordering::Acquire) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left.min(POLL)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(_) => break,
        }
    }
    Receipt::Unknown
}

// Map a host-approved interaction to a closed set of platform calls.
fn interaction(a: &Value, group: bool, target: u64) -> Option<(&'static str, Value)> {
    let digits = |s: &str| {
        !s.is_empty()
            && s.len() <= 20
            && !s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit())
    };
    let kind = a["kind"].as_str()?;
    if kind == "sendPoke" {
        let raw = a["targetUserId"].as_str()?;
        let uid = raw.parse::<u64>().ok()?;
        if !digits(raw) || uid > 9_007_199_254_740_991 {
            return None;
        }
        return if group {
            Some(("group_poke", json!({"group_id":target,"user_id":uid})))
        } else if target == uid {
            Some(("send_poke", json!({"user_id":target})))
        } else {
            None
        };
    }
    let mid = a["messageId"].as_str()?;
    if !digits(mid.strip_prefix('-').unwrap_or(mid)) {
        return None;
    }
    let id = mid
        .parse::<i64>()
        .ok()
        .filter(|n| n.unsigned_abs() <= 9_007_199_254_740_991)
        .map(Value::from)
        .unwrap_or_else(|| Value::from(mid));
    match kind {
        "reactEmoji" => {
            let emoji = a["emojiId"].as_str().filter(|s| digits(s))?;
            let set = a["set"].as_bool()?;
            Some((
                "set_msg_emoji_like",
                json!({"message_id":id,"emoji_id":emoji,"set":set}),
            ))
        }
        "recallMessage" => Some(("delete_msg", json!({"message_id":id}))),
        _ => None,
    }
}

pub(super) struct Batch {
    operation: Option<(&'static str, Value)>,
    pub turn: String,
    pub send_id: String,
    group: bool,
    target: u64,
    plan: Value,
}

impl Batch {
    pub fn parse(effect: &Value) -> Result<Self> {
        let err = "invalid_platform_plan";
        let (kind, id) = effect["key"]
            .as_str()
            .and_then(|k| k.split_once(':'))
            .ok_or(err)?;
        let target = id
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
            .ok_or(err)?;
        let turn = effect["turnId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(err)?
            .to_owned();
        let plan = &effect["plan"];
        let send_id = if effect["type"] == "toolSend" {
            plan["sendId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(err)?
                .to_owned()
        } else {
            String::new()
        };
        if let Some(a) = plan.get("interaction") {
            if send_id.is_empty()
                || !matches!(kind, "group" | "private")
                || !plan["messages"].as_array().is_some_and(Vec::is_empty)
                || !plan["wire"].is_null()
            {
                return Err(err);
            }
            let group = kind == "group";
            let operation = Some(interaction(a, group, target).ok_or(err)?);
            return Ok(Self {
                turn,
                send_id,
                group,
                target,
                operation,
                plan: Value::Null,
            });
        }
        let messages = plan["messages"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(err)?;
        let bubbles = plan["wire"]["bubbles"].as_array().ok_or(err)?;
        if !matches!(kind, "group" | "private")
            || messages.len() != bubbles.len()
            || !messages.iter().all(Value::is_string)
            || bubbles.iter().enumerate().any(|(i, b)| {
                !b.as_array().is_some_and(|parts| {
                    !parts.is_empty()
                        && parts
                            .iter()
                            .enumerate()
                            .all(|(j, p)| match p["type"].as_str() {
                                Some("reply" | "at" | "text") => true,
                                Some("face") => {
                                    effect["source"] == "repeat"
                                        && kind == "group"
                                        && bubbles.len() == 1
                                        && parts.len() <= 21
                                        && parts.iter().filter(|seg| seg["type"] == "face").count()
                                            <= 10
                                        && p["data"].as_object().is_some_and(|d| d.len() == 1)
                                        && p["data"]["id"].as_str().is_some_and(|s| {
                                            (1..=6).contains(&s.len())
                                                && s.bytes().all(|b| b.is_ascii_digit())
                                        })
                                }
                                Some("record" | "image") if plan["media"] == p["type"] => {
                                    messages.len() == 1
                                        && j + 1 == parts.len()
                                        && p["data"].as_object().is_some_and(|d| d.len() == 1)
                                        && p["data"]["file"]
                                            .as_str()
                                            .and_then(|v| v.strip_prefix("base64://"))
                                            .is_some_and(|v| {
                                                !v.is_empty()
                                                    && v.len() <= 32 * 1024 * 1024
                                                    && v.bytes().all(|b| {
                                                        b.is_ascii_alphanumeric()
                                                            || b"+/=".contains(&b)
                                                    })
                                            })
                                }
                                Some("image") => {
                                    !send_id.is_empty()
                                        && i + 1 == bubbles.len()
                                        && j + 1 == parts.len()
                                        && messages[i]
                                            .as_str()
                                            .is_some_and(|s| s.starts_with("[表情包:"))
                                        && p["data"].as_object().is_some_and(|d| d.len() == 1)
                                        && p["data"]["file"]
                                            .as_str()
                                            .and_then(|s| s.strip_prefix("base64://"))
                                            .is_some_and(|s| {
                                                !s.is_empty()
                                                    && s.len() <= 2 * 1024 * 1024
                                                    && s.bytes().all(|b| {
                                                        b.is_ascii_alphanumeric()
                                                            || b"+/=".contains(&b)
                                                    })
                                            })
                                }
                                _ => false,
                            })
                })
            })
        {
            return Err(err);
        }
        Ok(Self {
            turn,
            send_id,
            group: kind == "group",
            target,
            operation: None,
            plan: plan.clone(),
        })
    }

    fn deliver(&self, owner: &Shared, cancel: &Cancel, bubble: &Value) -> Receipt {
        if self.group {
            let nodes = &self.plan["wire"]["forwardNodes"];
            if self.plan["messages"]
                .as_array()
                .is_some_and(|m| m.len() == 1)
                && nodes.as_array().is_some_and(|v| !v.is_empty())
            {
                let r = request(
                    owner,
                    cancel,
                    "send_group_forward_msg",
                    json!({"group_id":self.target,"messages":nodes}),
                );
                if !matches!(r, Receipt::Rejected) {
                    return r;
                }
            }
            request(
                owner,
                cancel,
                "send_group_msg",
                json!({"group_id":self.target,"message":bubble}),
            )
        } else {
            request(
                owner,
                cancel,
                "send_private_msg",
                json!({"user_id":self.target,"message":bubble}),
            )
        }
    }

    pub fn send(self, owner: Arc<Shared>, cancel: Cancel) {
        if let Some((name, params)) = self.operation {
            let result = request(&owner, &cancel, name, params);
            if owner.stopped() || cancel.load(Ordering::Acquire) {
                return;
            }
            let mut frame = json!({"op":"confirmSend","turnId":self.turn,"sendId":self.send_id});
            match result {
                Receipt::Unknown => frame["deliveryUnknown"] = true.into(),
                Receipt::Accepted(_) => frame["sent"] = true.into(),
                Receipt::Rejected | Receipt::Unavailable => frame["sent"] = false.into(),
            }
            (owner.emit)(frame);
            return;
        }
        let mut rejected = false;
        let mut unknown = false;
        let mut sent = vec![];
        let mut ids = vec![];
        for (i, bubble) in self.plan["wire"]["bubbles"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            if i > 0 {
                let delay = self.plan["delays"][i - 1]
                    .as_u64()
                    .unwrap_or(0)
                    .min(900_000);
                if !owner.wait(Duration::from_millis(delay), &cancel) {
                    break;
                }
            }
            match self.deliver(&owner, &cancel, bubble) {
                Receipt::Accepted(id) => {
                    sent.push(&self.plan["messages"][i]);
                    ids.push(message_id(&id));
                }
                Receipt::Rejected => {
                    rejected = true;
                    continue;
                }
                Receipt::Unavailable => break,
                Receipt::Unknown => {
                    unknown = true;
                    break;
                }
            }
        }
        if owner.stopped() || cancel.load(Ordering::Acquire) {
            return;
        }
        let mut frame =
            json!({"op":"confirm","turnId":self.turn,"sentMessages":sent,"sentMessageIds":ids});
        if self.plan["media"] == "record" {
            let mut info = json!({"verified":false,"rejected":rejected});
            if let Some(id) = frame["sentMessageIds"][0]
                .as_i64()
                .or_else(|| frame["sentMessageIds"][0].as_str()?.parse().ok())
            {
                if self.plan["verify"] != false {
                    if let Receipt::Accepted(data) =
                        request(&owner, &cancel, "get_msg", json!({"message_id":id}))
                    {
                        let scope = if self.group {
                            format!("group:{}", self.target)
                        } else {
                            format!("private:{}", self.target)
                        };
                        let matches =
                            message_id(&data) == id || message_id(&data) == id.to_string();
                        let same = if self.group {
                            query::same_scope(&data, &scope)
                        } else {
                            data["group_id"].is_null()
                                && data["message_type"] != "group"
                                && (query::same_scope(&data, &scope)
                                    || data["target_id"] == self.target
                                    || data["target_id"] == self.target.to_string())
                        };
                        if matches
                            && same
                            && data["message"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|v| v["type"] == "record"))
                        {
                            info["verified"] = true.into()
                        }
                    }
                }
                if self.plan["readback"] == true {
                    if let Receipt::Accepted(data) = request(
                        &owner,
                        &cancel,
                        "fetch_ptt_text",
                        json!({"message_id":id.to_string()}),
                    ) {
                        if let Some(t) = data["text"]
                            .as_str()
                            .filter(|s| !hakimi_continuous::sensitive_text(s))
                        {
                            info["readback"] = t.chars().take(800).collect::<String>().into()
                        }
                    }
                }
            }
            frame["_voice"] = info;
        }
        if unknown {
            frame["deliveryUnknown"] = true.into();
        } else if sent.is_empty() {
            frame["sent"] = false.into();
        }
        if !self.send_id.is_empty() {
            frame["op"] = "confirmSend".into();
            frame["sendId"] = self.send_id.into();
        }
        (owner.emit)(frame);
    }
}
