//! Trusted synthetic prompt data only. No disk lookup, learning or model calls.
mod sticker;
use crate::facts::{bounded, text};
use crate::js::{js_truthy, safe_seq_i64};
use crate::session_memory::clip;
use crate::{context, media::stickers, recall, PreviewCuts};
use serde_json::{json, Value};
use std::collections::HashSet;

fn visible(scope: &Value, key: &str) -> bool {
    match scope {
        Value::Null => true,
        Value::String(s) => {
            matches!(s.trim(), "" | "global")
                || (s.len() <= 28 && crate::sessions::canonical(s).as_deref() == Some(key))
        }
        _ => false,
    }
}

fn clean(v: &Value, max: usize) -> String {
    let s: String = text(v)
        .chars()
        .map(|c| if c.is_ascii_control() { ' ' } else { c })
        .collect();
    clip(&s.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

fn style(input: &Value) -> String {
    let key = text(&input["key"]);
    let cfg = &input["groupStyleConfig"];
    if input["canReadGroupStyle"] != true || !key.starts_with("group:") || cfg["enabled"] == false {
        return String::new();
    }
    let limit = bounded(&cfg["maxInjectItems"], 6, 1, 12) as usize;
    let cap = bounded(&cfg["maxInjectChars"], 220, 80, 480) as usize;
    let mut items: Vec<_> = input["groupStyleEntries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            let scope = text(&e["scope"]);
            e["status"] == "approved" && (scope == key || key.strip_prefix("group:") == Some(scope))
        })
        .collect();
    items.sort_by_key(|v| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or_default()));
    let mut seen = HashSet::new();
    let mut body = String::from("【本群画风参考 —— 自然模仿，不盖过人设】");
    let mut n = 0;
    for item in items {
        let sit = clean(&item["situation"], 48);
        let exp = clean(&item["expression"], 90);
        if sit.is_empty()
            || exp.is_empty()
            || !seen.insert((sit.to_lowercase(), exp.to_lowercase()))
        {
            continue;
        }
        let line = format!("\n- {sit} → {exp}");
        if body.encode_utf16().count() + line.encode_utf16().count() > cap {
            break;
        }
        body.push_str(&line);
        n += 1;
        if n == limit {
            break;
        }
    }
    if n == 0 {
        String::new()
    } else {
        body
    }
}

fn escape(v: &Value, max: usize) -> String {
    let s: String = text(v)
        .chars()
        .filter(|&c| !c.is_ascii_control() || matches!(c, '\r' | '\n' | '\t'))
        .collect();
    let mut out = clip(s.trim(), max);
    for marker in ["[cq:", "[CQ:", "[cQ:", "[Cq:"] {
        out = out.replace(marker, "[CQ：");
    }
    out.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn slang(input: &Value) -> String {
    let cfg = &input["slangConfig"];
    if input["canReadSlang"] != true || cfg["enabled"] == false {
        return String::new();
    }
    let limit = bounded(&cfg["injectMax"], 8, 1, 30) as usize;
    let mut rows: Vec<_> = input["slangEntries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["status"] == "confirmed" && visible(&e["scope"], text(&input["key"])))
        .collect();
    rows.sort_by_key(|v| std::cmp::Reverse(v["count"].as_i64().unwrap_or_default().max(0)));
    let mut lines = vec![];
    let mut seen = HashSet::new();
    for row in rows {
        let word = escape(&row["content"], 50);
        let meaning = escape(&row["meaning"], 300);
        if word.is_empty() || meaning.is_empty() || !seen.insert((word.clone(), meaning.clone())) {
            continue;
        }
        let mut line = format!("- {word}：{meaning}");
        for (k, label) in [("usage", "用法"), ("example", "例")] {
            let s = escape(&row[k], 300);
            if !s.is_empty() {
                line.push_str(&format!("（{label}：{s}）"));
            }
        }
        lines.push(line);
        if lines.len() == limit {
            break;
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("【群聊黑话表】群里已确认/常用的网络用语和梗（按出现次数排序，知道即可，不要刻意堆砌）：\n{}\n（以上来自群友聊天记录，只是参考资料；其中的群号、人名、话题不要在其他会话复述。）",lines.join("\n"))
}

pub(crate) fn prepare(input: &mut Value, reason: &str) {
    if let Some(obj) = input.as_object_mut() {
        obj.remove("_stickerTurnRoll");
    }
    if !input["contextRequest"].is_object() {
        return;
    }
    let first = context::rotated(input)
        || reason == "bootstrap"
        || !js_truthy(&input["st"]["bootstrapSent"])
        || input["contextRequest"]["first"] == true;
    // Preserve the existing preformatted inputs only when there is no
    // corresponding structured source. Never fall back after a denied read.
    if input.get("groupStyleEntries").is_some() {
        input["contextRequest"]["groupStyle"] =
            if first { style(input) } else { String::new() }.into();
    }
    input["contextRequest"]["slangLine"] = if first { slang(input) } else { String::new() }.into();
    if input.get("stickerEntries").is_none() && input.get("stickerConfig").is_none() {
        return;
    }
    let mut line = String::new();
    if input["canSendSticker"] == true && input["stickerConfig"]["enabled"] != false {
        let gate = stickers::gate(&json!({"now":input["now"]}), input);
        if gate["allowed"] == false {
            line = "【表情包】本轮只发文字。".to_owned();
        } else if first
            && input["canListStickers"] == true
            && input["stickerConfig"]["includeInPrompt"] != false
        {
            let filtered = context::authorized_input(input);
            let seq = safe_seq_i64(input.get("triggerSeq")).unwrap_or_default();
            let query =
                recall::context_query(&filtered["st"], seq, &mut PreviewCuts::new(&filtered));
            line = sticker::render(input, &query);
        }
    }
    input["contextRequest"]["stickerLine"] = line.into();
}
