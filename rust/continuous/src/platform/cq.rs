//! Parse a string-format message before passing it to the same segment owner
//! as array-format events. Escaped CQ text must never turn into a segment.
use serde_json::{json, Value};

fn unescape(s: &str, parameter: bool) -> String {
    let mut s = s.replace("&#91;", "[").replace("&#93;", "]");
    if parameter {
        s = s.replace("&#44;", ",");
    }
    s.replace("&amp;", "&")
}

fn segment(body: &str) -> Option<Value> {
    let (kind, args) = body
        .split_once(',')
        .map_or((body, None), |(k, a)| (k, Some(a)));
    if kind.is_empty()
        || !kind
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return None;
    }
    let mut data = json!({});
    if let Some(args) = args {
        let mut pairs = args.split(',');
        let first = pairs.next()?;
        if !first.split_once('=').is_some_and(|(k, _)| !k.is_empty()) {
            return None;
        }
        for pair in std::iter::once(first).chain(pairs) {
            if let Some((k, v)) = pair.split_once('=').filter(|(k, _)| !k.is_empty()) {
                data[k.trim()] = unescape(v, true).into();
            }
        }
    }
    Some(json!({"type":kind,"data":data}))
}

fn parse(s: &str) -> Value {
    let mut rows = vec![];
    let mut pos = 0;
    let plain = |s: &str| json!({"type":"text","data":{"text":unescape(s,false)}});
    while let Some(begin) = s[pos..].find("[CQ:") {
        let start = pos + begin;
        let Some(end) = s[start..].find(']').map(|i| start + i) else {
            break;
        };
        if let Some(part) = segment(&s[start + 4..end]) {
            if pos < start {
                rows.push(plain(&s[pos..start]));
            }
            rows.push(part);
        } else {
            rows.push(plain(&s[pos..=end]));
        }
        pos = end + 1;
    }
    if pos < s.len() {
        rows.push(plain(&s[pos..]));
    }
    rows.into()
}

pub(super) fn normalize(v: &mut Value, depth: usize) {
    if depth > 6 {
        return;
    }
    if let Some(items) = v.as_array_mut() {
        for it in items {
            normalize(it, depth + 1);
        }
        return;
    }
    if !v.is_object() {
        return;
    }
    if let Some(raw) = v["message"].as_str() {
        let segments = parse(raw);
        if v.get("raw_message").is_none() {
            v["raw_message"] = v["message"].clone();
        }
        v["message"] = segments;
    }
    let node = v["type"] == "node";
    if node || v["sender"].is_object() || v.get("message_id").is_some() {
        if let Some(raw) = v["content"].as_str() {
            v["content"] = parse(raw);
        }
    }
    if v["messages"].is_array() {
        normalize(&mut v["messages"], depth + 1);
    }
    if v["data"].is_object() && (node || v["data"]["messages"].is_array()) {
        normalize(&mut v["data"], depth + 1);
    }
}
