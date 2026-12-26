//! Register as `pub mod video_ref;` in the library alongside `js`.
//! Pass raw JSON fields and Unix milliseconds. Bilibili uses host local
//! time, Douyin uses UTC+8. Parsed share targets still require authorization.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy};
use chrono::{Datelike, Local, TimeZone, Timelike, Utc};
use serde_json::{json, Value};

fn digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn word(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}

// JS \b uses ASCII word characters, even when the surrounding prose is Chinese.
fn bili_id(text: &str, bv: bool) -> Option<&str> {
    let bytes = text.as_bytes();
    for (i, pair) in bytes.windows(2).enumerate() {
        if i > 0 && word(&bytes[i - 1]) {
            continue;
        }
        let tail = &bytes[i + 2..];
        let (start, n) = if bv {
            if pair != b"BV"
                || !tail
                    .get(..10)
                    .is_some_and(|s| s.iter().all(u8::is_ascii_alphanumeric))
            {
                continue;
            }
            (i, 10)
        } else {
            if !pair.eq_ignore_ascii_case(b"av") {
                continue;
            }
            let len = tail
                .iter()
                .take(15)
                .take_while(|b| b.is_ascii_digit())
                .count();
            if len == 0 {
                continue;
            }
            (i + 2, len)
        };
        if !tail.get(n).is_some_and(word) {
            return text.get(start..i + 2 + n);
        }
    }
    None
}

fn after_marker<'a>(
    text: &'a str,
    marker: &str,
    query: bool,
    min: usize,
    max: usize,
    boundary: bool,
) -> Option<&'a str> {
    let bytes = text.as_bytes();
    for (i, prefix) in bytes.windows(marker.len()).enumerate() {
        if query && (i == 0 || !matches!(bytes[i - 1], b'?' | b'&')) {
            continue;
        }
        if !prefix.eq_ignore_ascii_case(marker.as_bytes()) {
            continue;
        }
        let start = i + prefix.len();
        let tail = &bytes[start..];
        let n = tail
            .iter()
            .take(max)
            .take_while(|b| b.is_ascii_digit())
            .count();
        if n >= min && (!boundary || !tail.get(n).is_some_and(word)) {
            return text.get(start..start + n);
        }
    }
    None
}

pub fn parse_video_identifier(input: &Value) -> Value {
    if !js_truthy(input) {
        return Value::Null;
    }
    let raw = js_to_string(input);
    let text = js_trim(&raw);
    let mut result = if let Some(bvid) = bili_id(text, true) {
        json!({"bvid":bvid,"aid":""})
    } else if let Some(aid) = bili_id(text, false) {
        json!({"bvid":"","aid":aid})
    } else if digits(text, 1, 15) {
        return json!({"bvid":"","aid":text});
    } else {
        return Value::Null;
    };
    if let Some(page) = after_marker(text, "p=", true, 1, 4, true)
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|p| *p > 0)
    {
        result["page"] = page.into();
    }
    result
}

pub fn extract_douyin_video_id(input: &Value) -> String {
    let raw = js_to_string(input);
    let text = js_trim(&raw);
    if digits(text, 6, 30) {
        return text.to_owned();
    }
    after_marker(text, "/video/", false, 6, 30, false)
        .or_else(|| after_marker(text, "modal_id=", true, 6, 30, false))
        .unwrap_or_default()
        .to_owned()
}

fn share_target(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "bili-dm" | "bili" | "dm" | "b站私信" | "私信"
    ) {
        return Some("bili-dm".into());
    }
    let (name, id) = lower.split_once([':', '：'])?;
    let id = js_trim(id);
    if !digits(id, 1, 20) {
        return None;
    }
    let kind = match js_trim(name) {
        "group" | "g" | "群" | "qq群" => "group",
        "private" | "p" | "qq" | "私聊" | "好友" => "private",
        "bili-dm" | "bili" | "dm" | "b站私信" => "bili-dm",
        _ => return None,
    };
    Some(format!("{kind}:{id}"))
}

pub fn parse_roam_share_targets(raw: &Value) -> Value {
    let mut targets = Vec::new();
    let mut invalid = Vec::new();
    let mut add = |s: &str| {
        let token = js_trim(s);
        if token.is_empty() {
            return false;
        }
        if let Some(t) = share_target(token) {
            if !targets.contains(&t) {
                targets.push(t)
            }
        } else {
            let reason = if digits(token, 5, 20) {
                "纯数字缺少前缀，请写成 group:群号 或 private:QQ号"
            } else {
                "格式无效，支持 group:群号、private:QQ号 或 bili-dm"
            };
            invalid.push(json!({"raw":token,"reason":reason}));
        }
        targets.len() == 10
    };
    if let Some(items) = raw.as_array() {
        for item in items {
            if add(&js_to_string(item)) {
                break;
            }
        }
    } else {
        for item in js_to_string(raw).split([',', '，', ';', '；', '\r', '\n']) {
            if add(item) {
                break;
            }
        }
    }
    json!({"targets":targets,"invalid":invalid})
}

fn minutes(s: &str, end: bool) -> Option<u32> {
    let (h, m) = js_trim(s).split_once(':')?;
    if !digits(h, 1, 2) || !digits(m, 2, 2) {
        return None;
    }
    let h = h.parse::<u32>().ok()?;
    let m = m.parse::<u32>().ok()?;
    (m < 60 && (h < 24 || end && h == 24 && m == 0)).then_some(h * 60 + m)
}

fn contains(start: u32, end: u32, current: u32) -> bool {
    if start <= end {
        (start..=end).contains(&current)
    } else {
        current >= start || current <= end
    }
}

/// Equal endpoints select just one local minute. Only the end may be 24:00.
pub fn is_time_in_window(window: &str, now_ms: i64) -> bool {
    let Some((left, right)) = window.split_once('-') else {
        return false;
    };
    let (Some(start), Some(end)) = (minutes(left, false), minutes(right, true)) else {
        return false;
    };
    Local
        .timestamp_millis_opt(now_ms)
        .single()
        .is_some_and(|t| contains(start, end, t.hour() * 60 + t.minute()))
}

pub fn get_beijing_date_parts(now_ms: i64) -> Value {
    let Some(t) = now_ms
        .checked_add(28_800_000)
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
    else {
        return Value::Null;
    };
    json!({"dateStr":format!("{}-{}",t.year(),t.format("%m-%d")),"hour":t.hour(),"minute":t.minute()})
}

/// Equal endpoints allow the entire day, including the final hour.
pub fn is_within_beijing_window(cfg: &Value, now_ms: i64) -> bool {
    let hour = |name: &str, default: u32| {
        cfg.get(name)
            .map(js_to_number)
            .filter(|n| n.is_finite())
            .map(|n| n.round().clamp(0., 23.) as u32)
            .unwrap_or(default)
    };
    let start = hour("allowedStartHour", 8);
    let end = hour("allowedEndHour", 23);
    start == end
        || get_beijing_date_parts(now_ms)["hour"]
            .as_u64()
            .is_some_and(|h| contains(start, end, h as u32))
}
