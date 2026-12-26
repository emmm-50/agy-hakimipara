//! Scope-bound read operations. Never return raw API packets, file references
//! or upstream diagnostic strings to the host.
#[path = "clip.rs"]
mod clip;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use delivery::{request, Receipt};
use hakimi_continuous::{sanitize_str, sensitive_text};
use std::path::Path;

impl Platform {
    pub(crate) fn cancel_query(&self, id: u64) {
        if let Ok(jobs) = self.jobs.lock() {
            if let Some(job) = jobs.active.iter().find(|j| j.query_id == Some(id)) {
                job.cancel.store(true, Ordering::Release);
            }
        }
    }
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
                crate::service_http::set_cancel(signal.clone());
                let result = read(&owner, &signal, &plan)
                    .unwrap_or_else(|code| json!({"ok":false,"error":code}));
                if !owner.stopped() && !signal.load(Ordering::Acquire) {
                    (owner.emit)(json!({"op":"platformQuery","id":id,"result":result}));
                }
            })
            .map_err(|_| "platform_thread_failed")?;
        jobs.active.push(Job {
            query_id: Some(id),
            thread,
            turn,
            cancel,
        });
        Ok(())
    }
}

pub(super) fn fetch(owner: &Shared, cancel: &Cancel, action: &str, params: Value) -> Result<Value> {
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

pub(super) fn number(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| *n != 0 && n.unsigned_abs() <= 9_007_199_254_740_991)
}

pub(super) fn clean(raw: &str, max: usize) -> String {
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

pub(super) fn same_scope(data: &Value, key: &str) -> bool {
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

fn message(owner: &Shared, cancel: &Cancel, plan: &Value) -> Result<Value> {
    let key = plan["key"].as_str().ok_or("invalid_read_scope")?;
    let id = number(&plan["messageId"]).ok_or("invalid_message_id")?;
    let data = fetch(owner, cancel, "get_msg", json!({"message_id":id}))?;
    if number(&data["message_id"]) != Some(id)
        || !same_scope(&data, key)
        || data["recalled"] == true
        || data["isRecalled"] == true
    {
        return Err("platform_scope_mismatch");
    }
    Ok(data)
}

fn selected(owner: &Shared, cancel: &Cancel, plan: &Value, online: bool) -> Result<Vec<Value>> {
    let rows = plan["visible"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 8)
        .ok_or("invalid_media_plan")?;
    if rows.iter().any(|r| {
        r["key"] != plan["key"]
            || r["messageId"] != plan["messageId"]
            || r["seq"] != rows[0]["seq"]
            || !matches!(r["index"].as_u64(), Some(1..=8))
    }) {
        return Err("invalid_media_plan");
    }
    let mut entries = inline::entries(owner, plan).unwrap_or_default();
    if !online {
        entries.retain(|x| encoded(&x["data"]).is_some())
    }
    if entries.len() == rows.len() {
        return Ok(entries);
    }
    let msg = match message(owner, cancel, plan) {
        Ok(d) => d,
        Err("platform_scope_mismatch") => return Err("platform_scope_mismatch"),
        Err(_) if !entries.is_empty() => return Ok(entries),
        Err(e) => return Err(e),
    };
    for (i, part) in parts(&msg)
        .iter()
        .filter(|x| inline::kind(x).is_some())
        .take(8)
        .enumerate()
    {
        if inline::kind(part) != plan["kind"].as_str()
            || !rows.iter().any(|r| r["index"] == i + 1)
            || entries.iter().any(|r| r["index"] == i + 1)
        {
            continue;
        }
        entries.push(json!({"index":i+1,"type":part["type"],"data":part["data"]}));
    }
    entries.sort_by_key(|v| v["index"].as_u64());
    Ok(entries)
}

fn encoded(data: &Value) -> Option<&str> {
    let s = ["base64", "data", "file", "url"]
        .into_iter()
        .find_map(|k| {
            data[k].as_str().filter(|s| {
                !s.is_empty()
                    && (matches!(k, "base64" | "data")
                        || s.starts_with("base64://")
                        || s.starts_with("data:"))
            })
        })?;
    let s = s.strip_prefix("base64://").unwrap_or(s);
    if s.starts_with("data:") {
        Some(s.split_once(";base64,")?.1)
    } else {
        Some(s)
    }
}
fn url(data: &Value) -> Option<&str> {
    ["url", "file"]
        .into_iter()
        .find_map(|k| data[k].as_str().filter(|s| s.starts_with("https://")))
}

// Gateway lookup accepts only a bare, bounded file token obtained from a
// scope-checked message. Never interpret the response as a filesystem path.
fn lookup(owner: &Shared, cancel: &Cancel, data: &Value, action: &str) -> Option<Value> {
    let safe = |v: &str| {
        !v.is_empty()
            && v.len() <= 512
            && !v.contains("..")
            && v.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.+=@-".contains(&c))
    };
    let id = ["file_id", "fileId"]
        .into_iter()
        .find_map(|k| data[k].as_str().filter(|s| safe(s)));
    let file = data["file"].as_str().filter(|s| safe(s)).or(id)?;
    let mut params = json!({"file":file});
    if action == "get_record" {
        params["out_format"] = "mp3".into()
    }
    if let Some(id) = id.filter(|_| action == "get_file") {
        params["file_id"] = id.into()
    }
    fetch(owner, cancel, action, params).ok()
}
fn picture(
    data: &Value,
    index: usize,
    sticker: bool,
    online: bool,
    reference: bool,
) -> Option<Value> {
    if let Some(pic) = super::picture::extract(data, index, sticker) {
        return Some(pic);
    }
    // Some gateways use data or a data URI in url. Preserve any declared
    // MIME type for picture::extract to compare with the actual bytes.
    if let Some(raw) = data["data"].as_str().or_else(|| {
        data["url"]
            .as_str()
            .filter(|s| s.starts_with("base64://") || s.starts_with("data:image/"))
    }) {
        if let Some(pic) = super::picture::extract(&json!({"base64":raw}), index, sticker) {
            return Some(pic);
        }
    }
    if !online {
        return None;
    }
    let mut pic = crate::web::reference(url(data)?).ok()?;
    // Match the MCP block limit. A generated-image reference bypasses MCP.
    if !reference && pic["data"].as_str()?.len() > 2 * 1024 * 1024 {
        return None;
    }
    pic["index"] = index.into();
    pic["kind"] = if sticker { "sticker" } else { "image" }.into();
    Some(pic)
}
fn images(owner: &Shared, cancel: &Cancel, plan: &Value) -> Result<Value> {
    let reference = plan["reference"] == true;
    let online = plan["online"] == true || reference;
    let mut pics = Vec::new();
    for entry in selected(owner, cancel, plan, online)? {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled");
        }
        let d = &entry["data"];
        let index = entry["index"].as_u64().ok_or("invalid_media_index")? as usize;
        let sticker = entry["type"] == "mface";
        let read = |v: &Value| picture(v, index, sticker, online, reference);
        let pic = read(d).or_else(|| {
            if entry["type"] == "face" {
                return None;
            }
            read(&lookup(owner, cancel, d, "get_image")?)
        });
        if let Some(pic) = pic {
            pics.push(pic)
        }
        if pics.len() == if reference { 2 } else { 5 } {
            break;
        }
    }
    if pics.is_empty() {
        return Err("image_unavailable");
    }
    Ok(json!({"ok":true,"images":pics}))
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
        for (i, p) in parts(node)
            .iter()
            .filter(|p| inline::kind(p).is_some())
            .enumerate()
        {
            if pics.len() >= max {
                break;
            }
            if matches!(p["type"].as_str(), Some("image" | "mface")) {
                if let Some(pic) = super::picture::extract(&p["data"], i + 1, p["type"] == "mface")
                {
                    pics.push(pic)
                }
            }
        }
        messages.push(json!({"sender":clean(name,40),"time":node["time"].as_i64(),"text":text,"textTruncated":truncated}));
    }
    if messages.is_empty() && !rows.is_empty() {
        return Err("invalid_forward_response");
    }
    Ok(json!({"ok":true,"messages":messages,"truncated":rows.len()>80,"images":pics}))
}

pub(super) fn read(owner: &Shared, cancel: &Cancel, plan: &Value) -> Result<Value> {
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
        Some("images") => images(owner, cancel, plan),
        Some("detail") => {
            let data = message(owner, cancel, plan)?;
            let (text, truncated) = description(&data);
            if text.is_empty() {
                return Err("invalid_message_response");
            }
            Ok(json!({"ok":true,"text":text,"textTruncated":truncated}))
        }
        _ => Err("unsupported_platform_read"),
    }
}

#[derive(Clone)]
pub(crate) struct MediaReader(pub(super) Arc<Shared>, pub(super) Value);
impl Platform {
    pub(crate) fn reader(&self) -> MediaReader {
        MediaReader(self.shared.clone(), self.info["mode"].clone())
    }
}
impl MediaReader {
    pub(crate) fn references(&self, plans: &[Value], cancel: &Cancel) -> Result<Vec<Value>> {
        let mut images = Vec::new();
        for plan in plans {
            let mut checked = plan.clone();
            checked["reference"] = true.into();
            let result = read(&self.0, cancel, &checked)?;
            let items = result["images"]
                .as_array()
                .filter(|items| !items.is_empty())
                .ok_or("reference_unavailable")?;
            images.extend(items.iter().take(2).cloned());
        }
        images.truncate(3);
        Ok(images)
    }
    fn clips(
        &self,
        root: &Path,
        plan: &Value,
        cancel: &Cancel,
        online: bool,
        video: bool,
    ) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        let limit: usize = if video { 50 << 20 } else { 8 << 20 };
        let mut error = if video {
            "video_unavailable"
        } else {
            "audio_unavailable"
        };
        for entry in selected(&self.0, cancel, plan, online)?.into_iter().take(2) {
            let source = &entry["data"];
            let actions: &[&str] = if video {
                &["get_file"]
            } else {
                &["get_record", "get_file"]
            };
            let fallback = actions
                .iter()
                .filter_map(|action| lookup(&self.0, cancel, source, action));
            for data in std::iter::once(source.clone()).chain(fallback) {
                if cancel.load(Ordering::Acquire) {
                    return Err("cancelled");
                }
                let body = encoded(&data)
                    .filter(|raw| raw.len() <= limit.div_ceil(3) * 4)
                    .and_then(|raw| STANDARD.decode(raw).ok())
                    .or_else(|| {
                        online
                            .then(|| crate::web::qq_media(url(&data)?, limit).ok())
                            .flatten()
                    });
                let Some(body) = body.filter(|v| !v.is_empty() && v.len() <= limit) else {
                    continue;
                };
                let parsed = if video {
                    clip::grid(root, &body, cancel)
                } else {
                    crate::voice::incoming(root, &body, &|| cancel.load(Ordering::Acquire))
                        .map_err(|_| "audio_decode_failed")
                };
                match parsed {
                    Ok(mut v) => {
                        v["index"] = entry["index"].clone();
                        result.push(v);
                        break;
                    }
                    Err(e) => error = e,
                }
            }
        }
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled");
        }
        if video && result.is_empty() {
            return Err(error);
        }
        Ok(result)
    }
    pub(crate) fn video(
        &self,
        root: &Path,
        plan: &Value,
        cancel: &Cancel,
        online: bool,
    ) -> Result<Value> {
        if plan["kind"] != "video" {
            return Err("invalid_media_plan");
        }
        let id = number(&plan["messageId"]).ok_or("invalid_message_id")?;
        let images = self.clips(root, plan, cancel, online, true)?;
        Ok(json!({"ok":true,"messageId":id,"mode":"grid","images":images}))
    }
    pub(crate) fn audio(
        &self,
        root: &Path,
        plan: &Value,
        cancel: &Cancel,
        online: bool,
    ) -> Result<Value> {
        if plan["kind"] != "audio" {
            return Err("invalid_media_plan");
        }
        let id = number(&plan["messageId"]).ok_or("invalid_message_id")?;
        let clips = self.clips(root, plan, cancel, online, false)?;
        let transcript = fetch(
            &self.0,
            cancel,
            "fetch_ptt_text",
            json!({"message_id":id.to_string()}),
        )
        .ok()
        .and_then(|r| {
            r["text"]
                .as_str()
                .or_else(|| r["data"]["text"].as_str())
                .map(|t| clean(t, 800))
        })
        .unwrap_or_default();
        if transcript.is_empty() && clips.is_empty() {
            return Err("audio_unavailable");
        }
        Ok(json!({"ok":true,"messageId":id,"transcript":transcript,"audios":clips}))
    }
}
