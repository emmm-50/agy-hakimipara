use super::*;
use crate::service_http::{public_text, Response};
use ureq::http::Uri;

pub(super) fn normalize(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() > 8192 || raw.contains(['\\', '\0']) {
        return None;
    }
    let (url, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    let (scheme, rest) = url.split_once("://")?;
    let (authority, resource) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if !authority.is_ascii() || authority.contains('@') || raw.contains(char::is_control) {
        return None;
    }
    let mut encoded = format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    );
    for b in resource.bytes() {
        if !b.is_ascii() || matches!(b, b' ' | b'"' | b'<' | b'>' | b'`' | b'{' | b'}') {
            use std::fmt::Write;
            write!(encoded, "%{b:02X}").ok()?;
        } else {
            encoded.push(b as char)
        }
    }
    let uri = encoded.parse::<Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("https" | "http"))
        || uri.authority()?.as_str().contains('@')
        || uri.host()?.is_empty()
    {
        return None;
    }
    let host = uri.host()?.to_ascii_lowercase();
    if !host.contains('.')
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host.ends_with(".internal")
    {
        return None;
    }
    let mut url = uri.to_string();
    if !fragment.is_empty() && !fragment.bytes().all(|c| c.is_ascii_digit()) {
        url.push('#');
        url.push_str(fragment);
    }
    Some(url)
}

fn redirect(current: &str, location: &str) -> Option<String> {
    let next = location.trim().split('#').next()?;
    if next.is_empty() {
        return None;
    }
    if next.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) {
        return normalize(next);
    }
    let uri = current.parse::<Uri>().ok()?;
    let scheme = uri.scheme_str()?;
    let origin = format!("{scheme}://{}", uri.authority()?);
    if next.starts_with("//") {
        return normalize(&format!("{scheme}:{next}"));
    }
    let path = uri.path();
    let target = if next.starts_with('/') {
        format!("{origin}{next}")
    } else if next.starts_with('?') {
        format!("{origin}{path}{next}")
    } else if next.split('/').next()?.contains(':') {
        return None;
    } else {
        format!("{origin}{}/{next}", path.rsplit_once('/')?.0)
    };
    normalize(&target)
}

pub(super) fn get(raw: &str, limit: usize, qq_only: bool) -> Result<(String, Response)> {
    follow(raw, limit, qq_only, false)
}
fn follow(raw: &str, limit: usize, qq_only: bool, document: bool) -> Result<(String, Response)> {
    if sensitive_text(raw) {
        return Err("web_url_blocked".into());
    }
    let mut url = normalize(raw).ok_or("invalid_web_url")?;
    for _ in 0..=5 {
        if cancelled() {
            return Err("cancelled".into());
        }
        if let Some(i) = url.find('#') {
            url.truncate(i)
        }
        if qq_only && !trusted_media(&url) {
            return Err("untrusted_reference_host".into());
        }
        if sensitive_text(&url) {
            return Err("web_url_blocked".into());
        }
        let accept = if document {
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        } else {
            "image/*,*/*;q=0.8"
        };
        let headers=[("User-Agent","Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36"),("Accept",accept),("Accept-Language","zh-CN,zh;q=0.9")];
        let response = if document {
            public_text(&url, &headers, limit)?
        } else {
            public_request(&url, "GET", &headers, &[], limit, 20)?
        };
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            return Ok((url, response));
        }
        let (_, location) = response
            .headers
            .iter()
            .find(|(k, _)| k == "location")
            .ok_or("missing_redirect")?;
        url = redirect(&url, location).ok_or("invalid_redirect")?;
    }
    Err("too_many_redirects".into())
}

pub(super) fn page(raw: &str) -> Result<Value> {
    let (url, response) = follow(raw, 50000, false, true)?;
    let text = String::from_utf8_lossy(&response.body);
    let body: String = text.chars().take(50000).collect();
    Ok(
        json!({"url":url,"statusCode":response.status,"truncated":body.chars().count()>=50000,"body":body}),
    )
}

pub(super) fn document(url: &str, limit: usize) -> Result<String> {
    let (_, response) = follow(url, limit, false, true)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("bing_http_{}", response.status));
    }
    Ok(String::from_utf8_lossy(&response.body)
        .chars()
        .take(limit)
        .collect())
}

fn download(url: &str) -> Result<Value> {
    let (_, response) = get(url, 8 * 1024 * 1024, false)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("image_http_{}", response.status));
    }
    let kind = crate::imagegen::mime(&response.body)?;
    let mut reply = crate::imagegen::packet(&response.body);
    reply["mimeType"] = kind.into();
    Ok(reply)
}

pub(super) fn picture(args: &Value) -> Result<Value> {
    let primary = text(&args["imageUrl"]);
    let backup = text(&args["fallbackUrl"]);
    if normalize(primary).is_none() || !backup.is_empty() && normalize(backup).is_none() {
        return Err("invalid_image_url".into());
    }
    let (mut packet, fallback) = match download(primary) {
        Ok(packet) => (packet, false),
        Err(e) if backup.is_empty() || backup == primary || cancelled() => return Err(e),
        Err(first) => (
            download(backup).map_err(|second| format!("{first}, {second}"))?,
            true,
        ),
    };
    packet["usedFallback"] = fallback.into();
    Ok(packet)
}

// Called only after the platform reader has matched the authorized message,
// conversation and media index. Reapply this allowlist to every redirect.
fn trusted_media(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && matches!(
            uri.host().unwrap_or("").to_ascii_lowercase().as_str(),
            "gchat.qpic.cn"
                | "c2cpicdw.qpic.cn"
                | "p.qpic.cn"
                | "gxh.vip.qq.com"
                | "multimedia.nt.qq.com"
                | "multimedia.nt.qq.com.cn"
        )
}

pub(crate) fn reference(url: &str) -> Result<Value> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let (_, response) = get(url, 8 * 1024 * 1024, true)?;
    if !(200..300).contains(&response.status) {
        return Err("reference_download_failed".into());
    }
    let mime = crate::imagegen::mime(&response.body)?;
    if mime == "image/gif" {
        return Err("unsupported_reference".into());
    }
    Ok(json!({"mimeType":mime,"data":STANDARD.encode(response.body)}))
}
