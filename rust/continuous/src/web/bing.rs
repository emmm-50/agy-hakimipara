use super::*;

fn encode(query: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char)
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
fn decode(raw: &str) -> String {
    let mut out = String::new();
    let mut pieces = raw.split('&');
    out.push_str(pieces.next().unwrap_or_default());
    for part in pieces {
        let parsed = part
            .get(..part.len().min(16))
            .unwrap_or(part)
            .split_once(';')
            .and_then(|(entity, _)| {
                let c = match entity {
                    "quot" => '"',
                    "apos" => '\'',
                    "lt" => '<',
                    "gt" => '>',
                    "nbsp" => ' ',
                    "amp" => '&',
                    _ => {
                        let code = entity.strip_prefix('#')?;
                        let num = if let Some(hex) = code.strip_prefix(['x', 'X']) {
                            u32::from_str_radix(hex, 16).ok()?
                        } else {
                            code.parse().ok()?
                        };
                        char::from_u32(num)?
                    }
                };
                Some((c, entity.len() + 1))
            });
        if let Some((c, n)) = parsed {
            out.push(c);
            out.push_str(&part[n..]);
        } else {
            out.push('&');
            out.push_str(part)
        }
    }
    out
}

fn plain(raw: &str) -> String {
    let decoded = decode(&raw.replace("<![CDATA[", "").replace("]]>", ""));
    let mut out = String::new();
    let mut inside = false;
    for c in decoded.chars() {
        if c == '<' {
            inside = true;
            out.push(' ')
        } else if inside && c == '>' {
            inside = false
        } else if !inside {
            out.push(c)
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tag<'a>(block: &'a str, name: &str) -> &'a str {
    let open = format!("<{name}");
    let end = format!("</{name}>");
    block
        .split_once(&open)
        .and_then(|(_, tail)| tail.split_once('>'))
        .and_then(|(_, tail)| tail.split_once(&end))
        .map_or("", |(s, _)| s)
}

fn results(doc: &str, rss: bool, max: usize) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let delimiter = if rss {
        "<item>"
    } else {
        "<li class=\"b_algo\""
    };
    for block in doc.split(delimiter).skip(1) {
        let (url, title, snippet) = if rss {
            let Some((block, _)) = block.split_once("</item>") else {
                continue;
            };
            (
                plain(tag(block, "link")),
                tag(block, "title"),
                tag(block, "description"),
            )
        } else {
            let Some(href) = block
                .split("href=\"")
                .skip(1)
                .filter_map(|s| s.split_once('"'))
                .map(|(href, _)| href)
                .find(|href| href.starts_with("http"))
            else {
                continue;
            };
            (decode(href), tag(block, "h2"), tag(block, "p"))
        };
        let Some(url) = fetch::normalize(&url) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let title = clip(&plain(title), 200);
        let snippet = clip(&plain(snippet), 500);
        let mut row = json!({"url":url,"title":if title.is_empty(){&url}else{&title}});
        if !snippet.is_empty() {
            row["snippet"] = snippet.into()
        }
        rows.push(row);
        if rows.len() >= max {
            break;
        }
    }
    rows
}

pub(super) fn search(query: &str, max: usize) -> Result<Vec<Value>> {
    let url = format!(
        "https://cn.bing.com/search?q={}&count={max}&setlang=zh-hans&cc=CN",
        encode(query)
    );
    if let Ok(doc) = fetch::document(&format!("{url}&format=rss"), 512000) {
        let rows = results(&doc, true, max);
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    Ok(results(&fetch::document(&url, 512000)?, false, max))
}

fn parse_images(doc: &str, max: usize) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for attr in doc
        .split("m=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"').map(|x| x.0))
    {
        if !attr.contains("murl") {
            continue;
        }
        let Ok(item) = serde_json::from_str::<Value>(&decode(attr)) else {
            continue;
        };
        let Some(url) = fetch::normalize(text(&item["murl"])) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let mut row = json!({"title":clip(&plain(text(&item["t"])),120),"imageUrl":url});
        for (key, field) in [("turl", "thumbUrl"), ("purl", "sourceUrl")] {
            if let Some(link) = fetch::normalize(text(&item[key])) {
                row[field] = link.into()
            }
        }
        let number = |field: &str| {
            item[field]
                .as_u64()
                .or_else(|| text(&item[field]).parse().ok())
                .filter(|n| *n > 0)
        };
        if let (Some(w), Some(h)) = (number("mw"), number("mh")) {
            row["width"] = w.into();
            row["height"] = h.into()
        }
        rows.push(row);
        if rows.len() >= max {
            break;
        }
    }
    rows
}

pub(super) fn images(query: &str, max: usize) -> Result<Value> {
    let mut success = false;
    let mut images = Vec::new();
    let mut error = String::new();
    for host in ["cn.bing.com", "www.bing.com"] {
        let url = format!(
            "https://{host}/images/async?q={}&first=1&count={}&mmasync=1",
            encode(query),
            (max * 2).clamp(8, 16)
        );
        match fetch::document(&url, 260000) {
            Ok(doc) => {
                success = true;
                images = parse_images(&doc, max);
                if !images.is_empty() {
                    break;
                }
            }
            Err(e) if cancelled() => return Err(e),
            Err(e) => error = e,
        }
    }
    if !success {
        return Err(error);
    }
    let note = if images.is_empty() {
        "没有搜到合适的图片，可换更具体的关键词。"
    } else {
        "imageUrl 是原图，thumbUrl 可作为 qq_send_web_image 的 fallbackUrl。"
    };
    Ok(
        json!({"ok":true,"provider":"bing-images","query":query,"count":images.len(),"images":images,"note":note}),
    )
}
