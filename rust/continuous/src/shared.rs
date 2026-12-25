//! Prompt injection from a caller-normalized ledger, with session-level visibility.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num};
use hakimi_bm25::hybrid::{select, Item};
use serde_json::Value;
use std::fmt::Write;

pub(crate) fn injection(input: &Value, query: &str) -> String {
    let request = &input["contextRequest"];
    let Some(entries) = request["sharedEntries"].as_array() else {
        return String::new();
    };
    let config = &request["sharedConfig"];
    let enabled = |field: &str| config.get(field).is_none_or(js_truthy);
    let limit = num(config.get("promptInjectMax"));
    let limit = if limit.is_finite() {
        limit.round().clamp(0.0, 40.0)
    } else {
        12.0
    };
    if !enabled("enabled") || limit == 0.0 {
        return String::new();
    }

    // A sender's isOwner flag never grants access to a group conversation.
    let key = input["key"].as_str().unwrap_or_default();
    let numeric = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    let owner = match &input["ownerQQ"] {
        Value::String(_) | Value::Number(_) => js_to_string(&input["ownerQQ"]),
        _ => String::new(),
    };
    let owner = js_trim(&owner);
    let private = numeric(owner) && key.strip_prefix("private:") == Some(owner);
    let allowed = if private {
        enabled("injectOwnerPrivate")
    } else {
        key.strip_prefix("group:").is_some_and(numeric) && enabled("injectGroupPublic")
    };
    if !allowed {
        return String::new();
    }

    // Filter before ranking so private entries cannot influence public BM25 scores.
    let visible: Vec<_> = entries
        .iter()
        .filter(|e| {
            (private || e["visibility"] == "public")
                && e["content"].as_str().is_some_and(|s| !s.is_empty())
        })
        .collect();
    if visible.is_empty() {
        return String::new();
    }
    let items: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let updated = js_to_number(&e["updatedAt"]);
            Item {
                key: (i + 1) as u32,
                text: js_to_string(&e["content"]),
                pinned: js_truthy(&e["pinned"]),
                time: if updated.is_nan() { 0.0 } else { updated },
            }
        })
        .collect();
    let mut out = if private {
        "【跨端共享记忆（与桌面客户端 & 主人私聊实时互通，可直接承接以下背景）】\n"
    } else {
        "【跨端日常记忆（仅公开日常部分，可自然融入群聊，勿刻意背诵）】\n"
    }
    .to_owned();
    for i in select(&items, js_trim(query), limit) {
        let entry = visible[i];
        let tag = if entry["visibility"] == "public" {
            "[公开日常]"
        } else {
            "[主人专属]"
        };
        let category = match entry["category"].as_str() {
            Some("preference") => "偏好/约定",
            Some("event") => "近期动态",
            Some("group_fun") => "群聊见闻",
            _ => "记忆",
        };
        writeln!(out, "- {tag}({category}) {}", items[i].text).unwrap();
    }
    out.push('\n');
    out
}
