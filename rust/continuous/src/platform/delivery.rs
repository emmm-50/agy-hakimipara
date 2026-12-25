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

fn http(owner: &Shared, base: &str, action: &str, params: &Value, timeout: Duration) -> Receipt {
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(timeout.min(Duration::from_secs(3))))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut req = agent.post(format!("{base}/{action}"));
    if let Some(auth) = &owner.auth {
        req = req.header("Authorization", auth.as_str());
    }
    let Ok(mut response) = req
        .header("Content-Type", "application/json")
        .send(params.to_string().as_bytes())
    else {
        return Receipt::Unknown;
    };
    if !response.status().is_success() {
        return Receipt::Unknown;
    }
    let Ok(bytes) = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
    else {
        return Receipt::Unknown;
    };
    serde_json::from_slice(&bytes).map_or(Receipt::Unknown, |v| receipt(&v))
}

pub(super) fn request(owner: &Shared, cancel: &Cancel, action: &str, params: Value) -> Receipt {
    let timeout = if action.starts_with("get_") {
        owner.timeout.min(Duration::from_millis(1800))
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
            http(owner, base, action, &params, timeout)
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

pub(super) struct Batch {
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
                Receipt::Rejected => continue,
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
