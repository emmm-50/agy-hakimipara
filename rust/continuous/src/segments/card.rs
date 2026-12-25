//! Bounded card previews. XML is scanned as plain text, never resolved.
use super::{field, forward_id, nonempty};
use crate::js::{js_to_string, js_trim};
use serde_json::Value;

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        rest = after;
        let mut replaced = false;
        for (key, ch) in [
            ("#91;", '['),
            ("#93;", ']'),
            ("#44;", ','),
            ("quot;", '"'),
            ("apos;", '\''),
            ("#39;", '\''),
            ("lt;", '<'),
            ("gt;", '>'),
            ("amp;", '&'),
        ] {
            if after
                .get(..key.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(key))
            {
                out.push(ch);
                rest = &after[key.len()..];
                replaced = true;
                break;
            }
        }
        if !replaced {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

fn cut(s: &str, max: usize) -> String {
    String::from_utf16_lossy(&s.encode_utf16().take(max).collect::<Vec<_>>())
}

fn clean(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut end = None;
    let mut space = false;
    for (i, c) in s.char_indices() {
        if c <= ' ' || c == '\x7f' || c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}') {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        if c == '【' && end.is_none() {
            let rest = &s[i + 3..];
            if let Some((n, _)) = rest.char_indices().take(41).find(|(_, c)| *c == '】') {
                if rest[..n].encode_utf16().count() <= 40 {
                    end = Some(i + 3 + n);
                    out.push('(');
                    continue;
                }
            }
        }
        if end == Some(i) {
            out.push(')');
            end = None;
            continue;
        }
        if c == '['
            && ["系统", "管理员", "主人专属", "安全规则", "角色卡"]
                .iter()
                .any(|p| s[i + 1..].trim_start().starts_with(p))
        {
            out.push('(');
        } else {
            out.push(c);
        }
    }
    if out.encode_utf16().count() > max {
        format!("{}…", cut(&out, max - 1))
    } else {
        out
    }
}

fn url(s: &str) -> String {
    let mut u = decode(js_trim(s));
    u.retain(|c| c > ' ' && !c.is_whitespace() && c != '\u{feff}');
    if u.starts_with("//") {
        u.insert_str(0, "https:");
    }
    let Some((scheme, rest)) = u.split_once("://") else {
        return String::new();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(h, p)| (h, Some(p)));
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        || host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        || port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        || rest.contains(['"', '\'', '<', '>'])
    {
        return String::new();
    }
    cut(&u, 360)
}

fn share(source: String, title: String, desc: String, url: String) -> (String, String) {
    let mut parts = Vec::new();
    if !source.is_empty() {
        parts.push(format!("来源: {source}"));
    }
    if !title.is_empty() {
        parts.push(format!("标题: {title}"));
    }
    if !desc.is_empty() && desc != title {
        parts.push(format!("摘要: {desc}"));
    }
    if !url.is_empty() {
        parts.push(format!("链接: {url}"));
    }
    let text = if parts.is_empty() {
        "[卡片消息]".into()
    } else {
        format!("[分享卡片 | {}]", parts.join(" | "))
    };
    (text, String::new())
}

fn multi(res: &str, title: &str, summary: &str, preview: &[String]) -> (String, String) {
    let id = forward_id(res);
    let mut out = "[转发消息".to_owned();
    if !id.is_empty() {
        out.push_str(&format!(" id={id}"));
    }
    out.push_str(" | ");
    out.push_str(title);
    if !summary.is_empty() {
        out.push_str(&format!(" ({summary})"));
    }
    if !preview.is_empty() {
        out.push_str(&format!(" | 预览: {}", preview.join(" / ")));
    }
    out.push(']');
    (out, id.into())
}

fn json_card(obj: Value) -> (String, String) {
    let prompt = clean(&nonempty(&obj, &["prompt"]), 120);
    let meta = &obj["meta"];
    let detail = &meta["detail"];
    let res = [detail, &obj, meta]
        .into_iter()
        .map(|v| nonempty(v, &["resid"]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if js_to_string(&obj["app"])
        .to_ascii_lowercase()
        .contains("multimsg")
        || (!res.is_empty()
            && (js_to_string(&obj["view"]).eq_ignore_ascii_case("contact")
                || detail["news"].is_array()))
    {
        let mut source = nonempty(detail, &["source"]);
        if source.is_empty() {
            source = prompt
                .strip_prefix("[聊天记录]")
                .unwrap_or(&prompt)
                .trim_start()
                .into();
        }
        if source.is_empty() {
            source = "群聊的聊天记录".into();
        }
        let previews: Vec<_> = detail["news"]
            .as_array()
            .into_iter()
            .flatten()
            .take(4)
            .map(|it| clean(&nonempty(it, &["text"]), 90))
            .filter(|s| !s.is_empty())
            .collect();
        return multi(
            &res,
            &clean(&source, 80),
            &clean(&nonempty(detail, &["summary"]), 60),
            &previews,
        );
    }
    let (mut source, mut title, mut desc, mut link) =
        (String::new(), String::new(), String::new(), String::new());
    for key in ["detail_1", "news", "music", "video", "detail", " trimmed"] {
        let sub = &meta[key];
        if !sub.is_object() {
            continue;
        }
        let mini = key == "detail_1";
        if source.is_empty() {
            source = clean(
                &nonempty(
                    sub,
                    if mini {
                        &["title", "appid"]
                    } else {
                        &["tag", "source", "app_name"]
                    },
                ),
                50,
            );
        }
        if title.is_empty() {
            title = clean(
                &nonempty(
                    sub,
                    if mini {
                        &["desc", "prompt"]
                    } else {
                        &["title", "name"]
                    },
                ),
                150,
            );
        }
        if !mini && desc.is_empty() {
            desc = clean(&nonempty(sub, &["desc", "summary"]), 150);
        }
        if link.is_empty() {
            link = [
                "qqdocurl",
                "jumpUrl",
                "url",
                "targetUrl",
                "musicUrl",
                "docurl",
            ]
            .iter()
            .map(|&k| url(&js_to_string(&sub[k])))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        }
    }
    if title.is_empty() {
        title = prompt;
        if let Some((prefix, rest)) = title.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if !rest.trim().is_empty()
                && ["分享", "小程序", "qq小程序", "链接", "音乐", "视频"]
                    .iter()
                    .any(|p| prefix.to_ascii_lowercase().starts_with(p))
            {
                title = rest.trim().into();
            }
        }
    }
    share(source, title, desc, link)
}

fn attr(s: &str, name: &str) -> String {
    for (pos, _) in s.to_ascii_lowercase().match_indices(name) {
        if pos > 0
            && (s.as_bytes()[pos - 1].is_ascii_alphanumeric() || s.as_bytes()[pos - 1] == b'_')
        {
            continue;
        }
        let Some(raw) = s[pos + name.len()..].trim_start().strip_prefix('=') else {
            continue;
        };
        let raw = raw.trim_start();
        if let Some(q @ ('"' | '\'')) = raw.chars().next() {
            if let Some((v, _)) = raw[1..].split_once(q) {
                return decode(v);
            }
        }
    }
    String::new()
}

fn xml_card(s: &str) -> Option<(String, String)> {
    let xml = decode(s);
    let lower = xml.to_ascii_lowercase();
    if lower
        .split("<!")
        .skip(1)
        .any(|s| s.trim_start().starts_with("doctype") || s.trim_start().starts_with("entity"))
    {
        return None;
    }
    let open = |name: &str| {
        lower
            .match_indices(name)
            .find_map(|(i, _)| {
                let tail = &xml[i + name.len()..];
                if tail.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                    return None;
                }
                tail.split_once('>').map(|(s, _)| s)
            })
            .unwrap_or("")
    };
    let texts = |name: &str, cap: usize| {
        let mut parts = Vec::new();
        let close = format!("</{name}>");
        let mut after = 0;
        for (pos, _) in lower.match_indices(&format!("<{name}")) {
            if pos < after {
                continue;
            }
            let start = pos + name.len() + 1;
            if !lower[start..].starts_with(|c: char| c == '>' || c.is_whitespace()) {
                continue;
            }
            let Some(offset) = lower[start..].find('>') else {
                break;
            };
            let body = start + offset + 1;
            let Some(length) = lower[body..].find(&close) else {
                break;
            };
            after = body + length + close.len();
            let raw = xml[body..body + length]
                .replace("<![CDATA[", "")
                .replace("]]>", "");
            let mut inside = false;
            let plain: String = raw
                .chars()
                .filter_map(|c| match c {
                    '<' => {
                        inside = true;
                        Some(' ')
                    }
                    '>' if inside => {
                        inside = false;
                        None
                    }
                    _ if inside => None,
                    _ => Some(c),
                })
                .collect();
            let text = clean(&decode(&plain), 150);
            if !text.is_empty() {
                parts.push(text);
            }
            if parts.len() == cap {
                break;
            }
        }
        parts
    };
    let attrs = open("<msg");
    let res = [
        attr(attrs, "m_resid"),
        attr(&xml, "m_resid"),
        attr(attrs, "resid"),
    ]
    .into_iter()
    .find(|v| !v.is_empty())
    .unwrap_or_default();
    let titles = texts("title", 5);
    let summary = texts("summary", 1).pop().unwrap_or_default();
    if !res.is_empty()
        || attr(attrs, "serviceid") == "35"
        || attr(attrs, "action").eq_ignore_ascii_case("viewmultimsg")
    {
        let title = titles.first().map_or("群聊的聊天记录", String::as_str);
        return Some(multi(
            &res,
            title,
            &summary,
            titles.get(1..).unwrap_or_default(),
        ));
    }
    let title = titles
        .into_iter()
        .next()
        .unwrap_or_else(|| clean(&attr(attrs, "brief"), 140));
    Some(share(
        clean(&attr(open("<source"), "name"), 50),
        title,
        summary,
        url(&attr(attrs, "url")),
    ))
}

pub(super) fn parse(kind: &str, d: &Value) -> (String, String) {
    let raw = if let Some(s) = d.as_str() {
        s.to_owned()
    } else {
        field(d, &["data", "content", kind])
    };
    if !raw.is_empty() && raw.len() <= 512 * 1024 {
        if kind == "xml" {
            if let Some(card) = xml_card(&raw) {
                return card;
            }
        } else {
            let object = |s: &str| {
                serde_json::from_str::<Value>(js_trim(s))
                    .ok()
                    .filter(Value::is_object)
            };
            if let Some(obj) = object(&raw).or_else(|| object(&decode(&raw))) {
                return json_card(obj);
            }
        }
    }
    ("[卡片消息]".into(), String::new())
}
