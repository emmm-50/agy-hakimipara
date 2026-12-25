//! Scope-bound read operations. Never return raw API packets, file references
//! or upstream diagnostic strings to the host.
use super::*;
use delivery::{request, Receipt};
use hakimi_continuous::{sanitize_str, sensitive_text};

impl Platform {
    pub(crate) fn query(&self, id: u64, plan: &Value) -> Result<()> {
        if !matches!(
            plan["kind"].as_str(),
            Some("contacts" | "images" | "detail" | "forward")
        ) {
            return Err("unsupported_platform_read");
        }
        let mut jobs = self.jobs.lock().map_err(|_| "platform_closed")?;
        jobs.active.retain(|job| !job.thread.is_finished());
        if jobs.active.len() >= 32 {
            return Err("platform_busy");
        }
        let owner = self.shared.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let plan = plan.clone();
        let turn = plan["turnId"].as_str().unwrap_or_default().to_owned();
        let thread = thread::Builder::new()
            .name("onebot-read".into())
            .spawn(move || {
                let result = read(&owner, &signal, &plan)
                    .unwrap_or_else(|code| json!({"ok":false,"error":code}));
                if !owner.stopped() && !signal.load(Ordering::Acquire) {
                    (owner.emit)(json!({"op":"platformQuery","id":id,"result":result}));
                }
            })
            .map_err(|_| "platform_thread_failed")?;
        jobs.active.push(Job {
            thread,
            turn,
            cancel,
        });
        Ok(())
    }
}

fn fetch(owner: &Shared, cancel: &Cancel, action: &str, params: Value) -> Result<Value> {
    match request(owner, cancel, action, params) {
        Receipt::Accepted(mut data) => {
            if let Some(token) = owner
                .auth
                .as_deref()
                .and_then(|s| s.strip_prefix("Bearer "))
            {
                if data.to_string().contains(token) {
                    return Err("platform_content_blocked");
                }
            }
            cq::normalize(&mut data, 0);
            Ok(data)
        }
        Receipt::Rejected => Err("platform_rejected"),
        Receipt::Unknown => Err("platform_response_missing"),
        Receipt::Unavailable => Err("platform_unavailable"),
    }
}

fn number(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| *n != 0 && n.unsigned_abs() <= 9_007_199_254_740_991)
}

fn clean(raw: &str, max: usize) -> String {
    if sensitive_text(raw)
        || raw.contains("://")
        || raw.contains("data:image/")
        || raw.contains("-----BEGIN")
    {
        return "（内容已隐藏）".into();
    }
    sanitize_str(raw)
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

fn contacts(owner: &Shared, cancel: &Cancel, plan: &Value) -> Result<Value> {
    let keys = plan["keys"].as_array().ok_or("invalid_platform_read")?;
    if keys.is_empty() {
        return Err("contacts_not_authorized");
    }
    let mut out = json!({"ok":true,"connected":true,"groups":[],"friends":[]});
    let mut succeeded = false;
    for (prefix, action, field, id) in [
        ("group:", "get_group_list", "groups", "group_id"),
        ("private:", "get_friend_list", "friends", "user_id"),
    ] {
        if !keys
            .iter()
            .any(|k| k.as_str().is_some_and(|s| s.starts_with(prefix)))
        {
            continue;
        }
        let Ok(Value::Array(items)) = fetch(owner, cancel, action, json!({})) else {
            out["partial"] = true.into();
            continue;
        };
        succeeded = true;
        let mut rows = vec![];
        for it in items {
            let Some(uid) = number(&it[id]).filter(|n| *n > 0) else {
                continue;
            };
            let key = format!("{prefix}{uid}");
            if !keys.iter().any(|k| k == &key) {
                continue;
            }
            let label = |k: &str| clean(it[k].as_str().unwrap_or_default(), 80);
            rows.push(if field=="groups"{
                json!({"group_id":uid.to_string(),"group_name":label("group_name"),"member_count":it["member_count"].as_u64().unwrap_or(0)})
            }else{
                json!({"user_id":uid.to_string(),"nickname":label("nickname"),"remark":label("remark")})
            });
            if rows.len() == 1000 {
                out["truncated"] = true.into();
                break;
            }
        }
        out[field] = rows.into();
    }
    if !succeeded {
        return Err("contacts_unavailable");
    }
    Ok(out)
}

fn same_scope(data: &Value, key: &str) -> bool {
    let group = number(&data["group_id"]);
    if let Some(id) = key.strip_prefix("group:") {
        return data["message_type"] != "private" && group.is_some_and(|n| n.to_string() == id);
    }
    let user = number(&data["user_id"]).or_else(|| number(&data["sender"]["user_id"]));
    group.is_none()
        && data["message_type"] != "group"
        && user.is_some_and(|n| key == format!("private:{n}"))
}

fn parts(node: &Value) -> &[Value] {
    node["message"]
        .as_array()
        .or_else(|| node["content"].as_array())
        .map_or(&[], Vec::as_slice)
}

fn description(node: &Value) -> (String, bool) {
    let mut body = String::new();
    for part in parts(node) {
        body.push_str(match part["type"].as_str() {
            Some("text") => part["data"]["text"].as_str().unwrap_or(""),
            Some("image" | "mface") => "[图片]",
            Some("face") => "[表情]",
            Some("reply") => "[引用消息]",
            Some("forward") => "[合并转发]",
            Some("at") => "@成员",
            _ => continue,
        });
    }
    (clean(&body, 600), body.chars().count() > 600)
}

fn images(node: &Value, allowed: Option<&[Value]>, max: usize, out: &mut Vec<Value>) {
    if max == 0 {
        return;
    }
    let mut index = 0;
    for part in parts(node) {
        if out.len() >= max {
            break;
        }
        if !matches!(
            part["type"].as_str(),
            Some("image" | "face" | "mface" | "video" | "record" | "file")
        ) {
            continue;
        }
        index += 1;
        if !matches!(part["type"].as_str(), Some("image" | "mface"))
            || allowed.is_some_and(|items| !items.iter().any(|i| i["index"] == index))
        {
            continue;
        }
        if let Some(image) = super::picture::extract(&part["data"], index, part["type"] == "mface")
        {
            out.push(image);
        }
    }
}

fn forward(data: &Value, max: usize) -> Result<Value> {
    let rows = data["messages"]
        .as_array()
        .or_else(|| data.as_array())
        .ok_or("invalid_forward_response")?;
    let mut messages = vec![];
    let mut pics = vec![];
    for raw in rows.iter().take(80) {
        let node = if raw["type"] == "node" {
            &raw["data"]
        } else {
            raw
        };
        let sender = &node["sender"];
        let name = [
            &sender["card"],
            &sender["nickname"],
            &node["nickname"],
            &node["name"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|s| !s.is_empty())
        .unwrap_or("未知");
        let (text, truncated) = description(node);
        if text.is_empty() {
            continue;
        }
        images(node, None, max, &mut pics);
        messages.push(json!({"sender":clean(name,40),"time":node["time"].as_i64(),"text":text,"textTruncated":truncated}));
    }
    if messages.is_empty() && !rows.is_empty() {
        return Err("invalid_forward_response");
    }
    Ok(json!({"ok":true,"messages":messages,"truncated":rows.len()>80,"images":pics}))
}

fn read(owner: &Shared, cancel: &Cancel, plan: &Value) -> Result<Value> {
    let key = plan["key"].as_str().unwrap_or_default();
    match plan["kind"].as_str() {
        Some("contacts") => contacts(owner, cancel, plan),
        Some("forward") => {
            let read = &plan["visible"];
            let data = fetch(owner, cancel, "get_forward_msg", json!({"id":read["id"]}))?;
            if !data["group_id"].is_null() && !same_scope(&data, key) {
                return Err("platform_scope_mismatch");
            }
            forward(
                &data,
                read["maxImages"].as_u64().unwrap_or_default().min(5) as usize,
            )
        }
        Some("images" | "detail") => {
            if plan["kind"] == "images" {
                if let Some(data) = super::inline::images(owner, plan) {
                    return Ok(data);
                }
            }
            let id = number(&plan["messageId"]).ok_or("invalid_message_id")?;
            let data = fetch(owner, cancel, "get_msg", json!({"message_id":id}))?;
            if number(&data["message_id"]) != Some(id)
                || !same_scope(&data, key)
                || data["recalled"] == true
                || data["isRecalled"] == true
            {
                return Err("platform_scope_mismatch");
            }
            if plan["kind"] == "detail" {
                let (text, truncated) = description(&data);
                if text.is_empty() {
                    return Err("invalid_message_response");
                }
                Ok(json!({"ok":true,"text":text,"textTruncated":truncated}))
            } else {
                let mut pics = vec![];
                let allowed = plan["visible"].as_array().ok_or("invalid_media_plan")?;
                images(&data, Some(allowed), 5, &mut pics);
                if pics.is_empty() {
                    return Err("no_supported_inline_image");
                }
                Ok(json!({"ok":true,"images":pics}))
            }
        }
        _ => Err("unsupported_platform_read"),
    }
}
