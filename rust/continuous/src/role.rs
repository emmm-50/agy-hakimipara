//! Reserved2 role excerpts from a caller-supplied card and delivery metadata.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num, num_json};
use hakimi_bm25::text::truncate_text_cut;
use serde_json::{json, Value};

fn mode(tag: &str) -> Option<u8> {
    let tag = js_trim(tag);
    match tag.to_ascii_lowercase().as_str() {
        "二代" | "v2" | "reserved2" => Some(2),
        "一代" | "v1" | "reserved" => Some(1),
        _ => match tag.strip_suffix('代').map(js_trim) {
            Some("1") => Some(1),
            Some("2") => Some(2),
            _ => None,
        },
    }
}

fn heading(line: &str) -> Option<(u8, String)> {
    let title = line.trim_start_matches('#');
    let hashes = line.len() - title.len();
    if !(1..=6).contains(&hashes)
        || !title.starts_with(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
    {
        return None;
    }
    let mut selected = 0;
    let mut clean = String::new();
    let mut open = None;
    let mut start = 0;
    for (pos, c) in title.char_indices() {
        if "[〔（(".contains(c) {
            open = Some((pos, pos + c.len_utf8()));
        }
        if "]〕）)".contains(c) {
            if let Some((left, body)) = open.take() {
                if let Some(m) = mode(&title[body..pos]) {
                    selected = selected.max(m);
                    clean.push_str(&title[start..left]);
                    start = pos + c.len_utf8();
                }
            }
        }
    }
    clean.push_str(&title[start..]);
    let mut heading = format!("{} ", &line[..hashes]);
    let mut space = false;
    for c in js_trim(&clean).chars() {
        let next = matches!(c, ' ' | '\t');
        if !next || !space {
            heading.push(c);
        } else if heading.ends_with('\t') {
            heading.pop();
            heading.push(' ');
        }
        space = next;
    }
    Some((selected, heading))
}

fn example(line: &str) -> String {
    let cjk = |c: char| matches!(c,'\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{3000}'..='\u{303f}');
    let blocked = |c: char| "/\\()[]{}\"'<>|&=:;,.。，、".contains(c);
    let mut chars = line.chars().peekable();
    let mut prev = '\0';
    let mut out = String::new();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or_default();
        if matches!(c, ' ' | '\t') && (cjk(prev) || cjk(next)) && !blocked(prev) && !blocked(next) {
            out.push('，');
        } else {
            out.push(c);
        }
        prev = c;
    }
    out
}

fn excerpt(card: &Value) -> String {
    let raw = card["text"]
        .as_str()
        .unwrap_or("")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut keep = true;
    let mut selected = String::new();
    for line in raw.split('\n') {
        let title = heading(line);
        if let Some((mode, _)) = &title {
            keep = *mode != 1;
        }
        if !keep {
            continue;
        }
        let line = title.as_ref().map_or(line, |(_, title)| title.as_str());
        if !selected.is_empty() && !selected.ends_with("\n\n") {
            selected.push('\n');
        }
        selected.push_str(line);
    }
    // The mode filter precedes truncation, the legacy line filter follows it.
    let max = num(card.get("maxChars"));
    let max = if max.is_finite() {
        max.round().clamp(1000.0, 20000.0) as usize
    } else {
        8000
    };
    let units: Vec<_> = js_trim(&selected).encode_utf16().collect();
    let raw = String::from_utf16_lossy(&units[..truncate_text_cut(&units, max)]);
    let mut examples = false;
    let mut kept = Vec::new();
    for line in raw.split('\n') {
        if line.starts_with("##") && line.contains("回复示例") {
            examples = true;
            kept.push(line.replacen(
                "（空格代表前后分两条消息回答）",
                "（示例中已用逗号表示停顿；想分多条请用数组）",
                1,
            ));
            continue;
        }
        if line.starts_with("# ") || line.starts_with("## ") {
            examples = false;
        }
        if examples {
            kept.push(example(line));
        } else if !line.to_ascii_lowercase().contains("[silent]")
            && ![
                "空格分隔",
                "按空格",
                "用空格",
                "空格分句",
                "空格代表",
                "自动转发",
                "回复会自动",
            ]
            .iter()
            .any(|s| line.contains(s))
        {
            kept.push(line.to_owned());
        }
    }
    kept.join("\n")
}

// revision replaces the file signature. No card or session files are opened.
fn plan(input: &Value, st: &Value, first: bool) -> (bool, Value) {
    let card = &input["contextRequest"]["roleCard"];
    let role = input["sessionRole"].as_str().unwrap_or("");
    let session = js_to_string(&card["sessionTag"]);
    let stats = !session.is_empty()
        && (card.get("rotationCount").is_some() || card.get("conversationId").is_some());
    let mut sig = format!("{role}:{}@{session}", js_to_string(&card["revision"]));
    let mut conv = String::new();
    if stats {
        let r = js_to_number(&card["rotationCount"]);
        sig.push_str(&format!(
            ":r{}",
            if r.is_nan() || r == 0.0 { 0.0 } else { r }
        ));
        if js_truthy(&card["conversationId"]) {
            conv = js_trim(&js_to_string(&card["conversationId"])).to_owned();
        }
    }
    let prev = &st["roleInjection"];
    let changed = js_truthy(&prev["convId"]) && !conv.is_empty() && prev["convId"] != conv.as_str();
    let reset = first || prev["sig"] != sig.as_str() || changed || (stats && conv.is_empty());
    let n = if reset {
        0.0
    } else {
        js_to_number(&prev["n"]).max(0.0)
    };
    let every = js_to_number(&card["injectEveryNWakes"]);
    let every = if every.is_nan() || every == 0.0 {
        12.0
    } else {
        every.max(1.0)
    };
    (
        n % every == 0.0,
        json!({"sig":sig,"convId":conv,"n":num_json(n+1.0)}),
    )
}

pub(crate) fn pick(input: &Value, first: bool) -> Option<Value> {
    let card = &input["contextRequest"]["roleCard"];
    if !card.is_object() {
        return None;
    }
    let role = input["sessionRole"].as_str().unwrap_or("");
    if role.is_empty() {
        return Some(json!({"full":false,"text":""}));
    }
    let full = !js_truthy(&input["key"]) || plan(input, &input["st"], first).0;
    let text = if full {
        excerpt(card)
    } else {
        format!("【当前角色】{role}")
    };
    Some(json!({"full":full,"text":text}))
}

pub(crate) fn delivered(input: &Value, st: &mut Value, first: bool) {
    if input["delivered"] == false
        || !input["contextRequest"]["roleCard"].is_object()
        || !js_truthy(&input["key"])
        || input["sessionRole"].as_str().is_none_or(str::is_empty)
    {
        return;
    }
    st["roleInjection"] = plan(input, st, first).1;
}
