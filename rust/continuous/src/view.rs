use crate::js::{js_to_number, js_to_string, safe_seq_i64};
use chrono::{Datelike, Local, TimeZone, Timelike};
use serde_json::{Map, Value};

const MAX_JS_DATE_MS: i64 = 8_640_000_000_000_000;
const DEFAULT_FALSE_FIELDS: [&str; 5] = [
    "quoteTargetIsSelf",
    "isOwner",
    "isSelf",
    "hasMedia",
    "hasForward",
];

const OPTIONAL_FIELDS: [&str; 12] = [
    "seq",
    "messageId",
    "sender",
    "userId",
    "text",
    "plain",
    "tail",
    "kind",
    "ownerLabel",
    "media",
    "forwardIds",
    "nestedForwardIds",
];

const MEDIA_OPTIONAL_KEYS: [&str; 3] = ["file", "url", "faceId"];

fn local_datetime_from_i64(ms: i64) -> Option<chrono::DateTime<Local>> {
    if ms.unsigned_abs() > MAX_JS_DATE_MS as u64 {
        return None;
    }
    Local.timestamp_millis_opt(ms).single()
}

fn local_datetime_from_f64(ms: f64) -> Option<chrono::DateTime<Local>> {
    if !ms.is_finite() || ms.abs() > MAX_JS_DATE_MS as f64 {
        return None;
    }
    Local.timestamp_millis_opt(ms.trunc() as i64).single()
}

fn local_stamp(ms: f64, now: i64) -> String {
    let d = match local_datetime_from_f64(ms) {
        Some(dt) => dt,
        None => return String::new(),
    };
    let same_day = match local_datetime_from_i64(now) {
        Some(a) => a.year() == d.year() && a.month() == d.month() && a.day() == d.day(),
        None => false,
    };
    if same_day {
        format!("{:02}:{:02}", d.hour(), d.minute())
    } else {
        format!(
            "{:02}-{:02} {:02}:{:02}",
            d.month(),
            d.day(),
            d.hour(),
            d.minute()
        )
    }
}

fn age_text(ms: f64, now: i64) -> String {
    let diff = now as f64 - ms;
    let sec_f = if diff.is_finite() {
        (diff / 1000.0).floor().max(0.0)
    } else {
        0.0
    };
    if sec_f < 60.0 {
        return format!("{}s", sec_f as u64);
    }
    let min_f = (sec_f / 60.0).floor();
    if min_f < 60.0 {
        return format!("{}m", min_f as u64);
    }
    let hour_f = (min_f / 60.0).floor();
    if hour_f < 24.0 {
        return format!("{}h", hour_f as u64);
    }
    let day_f = (hour_f / 24.0).floor();
    if day_f <= u64::MAX as f64 {
        format!("{}d", day_f as u64)
    } else {
        format!("{}d", day_f)
    }
}

fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\r' | '\n' | '\u{2028}' | '\u{2029}' | '\u{0085}' | '\u{000b}' | '\u{000c}'
    )
}

fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
}

pub(crate) fn sanitize_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_newline = false;
    for c in s.chars() {
        if c == '\u{3010}' {
            out.push('[');
            prev_newline = false;
        } else if c == '\u{3011}' {
            out.push(']');
            prev_newline = false;
        } else if is_line_break(c) {
            if !prev_newline {
                out.push(' ');
                prev_newline = true;
            }
        } else if is_zero_width(c) {
            // Line-break collapsing runs before zero-width removal in JS,
            // so "\n\u200b\n" produces two spaces rather than one.
            prev_newline = false;
        } else {
            out.push(c);
            prev_newline = false;
        }
    }
    out
}

fn sanitize_value(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => sanitize_str(s),
        Some(other) => sanitize_str(&js_to_string(other)),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(arr) => arr.is_empty(),
        _ => false,
    }
}

fn compact_media_in_place(media: &mut [Value], can_resolve_by_message: bool) {
    for (idx, item) in media.iter_mut().enumerate() {
        let obj = match item.as_object_mut() {
            Some(map) => map,
            None => continue,
        };
        if can_resolve_by_message {
            obj.remove("file");
            obj.remove("url");
            if matches!(obj.get("index"), None | Some(Value::Null)) {
                obj.insert("index".to_string(), Value::from(idx + 1));
            }
        } else if matches!((obj.get("file"), obj.get("url")), (Some(f), Some(u)) if f == u) {
            obj.remove("file");
        }
        for key in MEDIA_OPTIONAL_KEYS {
            if matches!(obj.get(key), Some(v) if is_empty(v)) {
                obj.remove(key);
            }
        }
    }
}

/// Format epoch milliseconds as local `HH:MM`, or empty string if out of JS Date range.
pub fn clock(now: i64) -> String {
    match local_datetime_from_i64(now) {
        Some(d) => format!("{:02}:{:02}", d.hour(), d.minute()),
        None => String::new(),
    }
}

/// Format relative age (`3s` / `18m` / `2h` / `3d`), or empty string when `time` is invalid/<=0.
pub fn age(time: &Value, now: i64) -> String {
    let t = js_to_number(time);
    if !t.is_finite() || t <= 0.0 {
        return String::new();
    }
    age_text(t, now)
}

/// Compact a model-facing message value according to `src/qq-model-view.js` (`compactModelMessage`).
pub fn compact(msg: &Value, now: i64) -> Value {
    match msg {
        Value::String(s) => Value::String(sanitize_str(s)),
        Value::Object(src) => {
            let mut result = src.clone();
            result.remove("relatedSpeaker");

            if let Some(Value::Object(q)) = src.get("quote") {
                let mut clean_quote = Map::with_capacity(2);
                clean_quote.insert(
                    "sender".to_string(),
                    Value::String(sanitize_value(q.get("sender"))),
                );
                clean_quote.insert(
                    "text".to_string(),
                    Value::String(sanitize_value(q.get("text"))),
                );
                result.insert("quote".to_string(), Value::Object(clean_quote));
            }

            for key in ["sender", "text", "plain", "tail"] {
                if let Some(Value::String(s)) = result.get_mut(key) {
                    *s = sanitize_str(s);
                }
            }

            let dup_plain = matches!(
                (result.get("text"), result.get("plain")),
                (Some(Value::String(t)), Some(Value::String(p))) if t == p
            );
            if dup_plain {
                result.remove("plain");
            }
            let dup_tail = match result.get("tail") {
                Some(Value::String(tail)) => {
                    matches!(result.get("text"), Some(Value::String(t)) if t == tail)
                        || matches!(result.get("plain"), Some(Value::String(p)) if p == tail)
                }
                _ => false,
            };
            if dup_tail {
                result.remove("tail");
            }

            for key in OPTIONAL_FIELDS {
                if matches!(result.get(key), Some(v) if is_empty(v)) {
                    result.remove(key);
                }
            }
            for key in DEFAULT_FALSE_FIELDS {
                if matches!(result.get(key), Some(Value::Bool(false))) {
                    result.remove(key);
                }
            }

            if let Some(time_val) = src.get("time") {
                let stamp = js_to_number(time_val);
                if stamp.is_finite() && stamp > 0.0 {
                    result.remove("time");
                    result.insert("at".to_string(), Value::String(local_stamp(stamp, now)));
                    result.insert("ago".to_string(), Value::String(age_text(stamp, now)));
                }
            }

            let can_resolve_by_message = safe_seq_i64(src.get("seq")).is_some_and(|seq| seq > 0);
            if let Some(Value::Array(media)) = result.get_mut("media") {
                compact_media_in_place(media, can_resolve_by_message);
            }

            Value::Object(result)
        }
        other => other.clone(),
    }
}
