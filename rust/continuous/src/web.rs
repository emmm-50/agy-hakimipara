//! Read-only web tools. The host owns authorization and activation, the
//! shared transport validates and pins the destination on every hop.
mod bing;
mod fetch;
use crate::service_http::{cancelled, public_request};
pub(crate) use fetch::reference;
use hakimi_continuous::sensitive_text;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;

fn clean_query(raw: &str) -> Result<String> {
    let mut query = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '['
            && chars
                .as_str()
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case("cq:"))
        {
            if let Some((_, rest)) = chars.as_str().split_once(']') {
                chars = rest.chars();
                query.push(' ');
                continue;
            }
        }
        query.push(if c.is_ascii_control() { ' ' } else { c });
    }
    let clean = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut budget = 120;
    let limited: String = clean
        .chars()
        .take_while(|c| {
            budget -= c.len_utf16() as i32;
            budget >= 0
        })
        .collect();
    if limited.is_empty() || sensitive_text(&limited) {
        return Err("invalid_search_query".into());
    }
    Ok(limited)
}

fn clip(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default().trim()
}

fn deepseek(query: &str, cfg: &Value, max: usize) -> Result<Vec<Value>> {
    const BASE: &str = "https://api.deepseek.com/anthropic/v1";
    let key = text(&cfg["apiKey"]);
    if key.is_empty() {
        return Err("missing_search_key".into());
    }
    let base = text(&cfg["baseURL"]).trim_end_matches('/');
    if !base.is_empty() && base != BASE {
        return Err("unsupported_search_endpoint".into());
    }
    let number = |field: &str, default: u64, min, max| {
        cfg[field].as_u64().unwrap_or(default).clamp(min, max)
    };
    let request = json!({"model":cfg["model"].as_str().filter(|s|!s.trim().is_empty()).unwrap_or("deepseek-v4-flash"),
        "max_tokens":number("maxTokens",4096,256,8192),
        "messages":[{"role":"user","content":[{"type":"text","text":format!("Perform a web search for the query: {query}")}]}],
        "tools":[{"type":"web_search_20250305","name":"web_search","max_uses":number("maxUses",5,1,5)}]});
    let bearer = format!("Bearer {key}");
    let response = public_request(
        &format!("{BASE}/messages"),
        "POST",
        &[
            ("x-api-key", key),
            ("authorization", &bearer),
            ("anthropic-version", "2023-06-01"),
            ("content-type", "application/json"),
            ("accept", "application/json"),
        ],
        request.to_string().as_bytes(),
        2 * 1024 * 1024,
        number("timeoutMs", 35000, 5000, 120000).div_ceil(1000),
    )?;
    if !(200..300).contains(&response.status) {
        return Err(format!("deepseek_http_{}", response.status));
    }
    let value: Value =
        serde_json::from_slice(&response.body).map_err(|_| "invalid_search_response")?;
    let blocks = array(&value["content"]);
    let redact = |v: &Value, n| clip(&text(v).replace(key, "[REDACTED]"), n);
    let mut snippets = HashMap::new();
    for block in blocks.iter().filter(|b| b["type"] == "text") {
        for cite in array(&block["citations"]) {
            if let Some(url) = fetch::normalize(text(&cite["url"])) {
                if !text(&cite["cited_text"]).is_empty() {
                    snippets
                        .entry(url)
                        .or_insert_with(|| redact(&cite["cited_text"], 500));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut found = false;
    let mut results = Vec::new();
    for block in blocks
        .iter()
        .filter(|b| b["type"] == "web_search_tool_result")
    {
        if !block["content"].is_array() {
            continue;
        }
        found = true;
        for item in array(&block["content"])
            .iter()
            .filter(|x| x["type"] == "web_search_result")
        {
            let Some(url) = fetch::normalize(text(&item["url"])) else {
                continue;
            };
            if url.contains(key) || !seen.insert(url.clone()) {
                continue;
            }
            let mut row = json!({"title":redact(&item["title"],200),"url":url});
            if let Some(snippet) = snippets.remove(&url) {
                row["snippet"] = snippet.into()
            }
            if !text(&item["page_age"]).is_empty() {
                row["publishedAt"] = redact(&item["page_age"], 40).into()
            }
            results.push(row);
            if results.len() >= max {
                return Ok(results);
            }
        }
    }
    if !found {
        return Err("search_tool_not_triggered".into());
    }
    Ok(results)
}

fn search(query: &str, cfg: &Value) -> Result<Value> {
    let max = cfg["maxResults"].as_u64().unwrap_or(8).clamp(1, 20) as usize;
    let mut note = String::new();
    let mut out = match text(&cfg["provider"]) {
        "bing" => json!({"query":query,"provider":"bing","results":bing::search(query,max)?}),
        provider @ ("deepseek" | "auto" | "") => match deepseek(query, cfg, max) {
            Ok(rows) => json!({"query":query,"provider":"deepseek","results":rows}),
            Err(e) if provider == "deepseek" || cancelled() => return Err(e),
            Err(e) => {
                let rows = bing::search(query, max).map_err(|bing| format!("{e}, {bing}"))?;
                note = format!("DeepSeek 搜索不可用（{e}），已回退 Bing。");
                json!({"query":query,"provider":"bing","results":rows,"fallbackFrom":"deepseek"})
            }
        },
        _ => return Err("invalid_search_provider".into()),
    };
    if array(&out["results"]).is_empty() {
        note.push_str("没有搜到结果，可换个说法或加限定词，仍为空就不要再重复搜索。")
    }
    if !note.is_empty() {
        out["note"] = note.into()
    }
    Ok(out)
}

type Entry = ([u8; 32], Instant, Value);
static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
pub(crate) fn handle(name: &str, cfg: &Value, args: &Value, online: bool) -> Result<Value> {
    if !online {
        return Err("web_disabled".into());
    }
    if cancelled() {
        return Err("cancelled".into());
    }
    match name {
        "web_fetch" => return fetch::page(text(&args["url"])),
        "qq_send_web_image" | "sendWebImage" => return fetch::picture(args),
        "web_search" | "web_image_search" => (),
        _ => return Err("unknown_web_tool".into()),
    }
    let q = clean_query(text(&args["query"]))?;
    let limit = match args.get("limit") {
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=10).contains(n))
            .ok_or("invalid_image_limit")?,
        None => 6,
    };
    // Hash the trusted configuration as part of the key, without retaining
    // provider credentials. Never hold this lock during network operations.
    let id: [u8; 32] = Sha256::digest(json!([name, cfg, q, limit]).to_string()).into();
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|(_, at, _)| at.elapsed() < Duration::from_secs(300));
        if let Some((_, _, v)) = cache.iter().find(|(k, _, _)| *k == id) {
            return Ok(v.clone());
        }
    }
    let result = if name == "web_image_search" {
        bing::images(&q, limit as usize)?
    } else {
        search(&q, cfg)?
    };
    if cancelled() {
        return Err("cancelled".into());
    }
    if let Ok(mut cache) = CACHE.lock() {
        if cache.len() >= 64 {
            cache.pop_front();
        }
        cache.push_back((id, Instant::now(), result.clone()));
    }
    Ok(result)
}

pub(crate) fn qq_media(url: &str, limit: usize) -> Result<Vec<u8>> {
    let (_, r) = fetch::get(url, limit, true)?;
    if r.status != 200 {
        return Err("media_download_failed".into());
    }
    Ok(r.body)
}
