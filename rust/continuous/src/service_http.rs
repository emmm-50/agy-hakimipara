//! No inherited proxy, cookie jar or redirects. Pin the checked address for
//! the connection while preserving the original TLS host and certificate.
use curl::easy::{Easy, List};
use std::{
    cell::RefCell,
    net::{Ipv4Addr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
thread_local! {static STOP:RefCell<Option<Arc<AtomicBool>>>=const {RefCell::new(None)};}
pub fn set_cancel(flag: Arc<AtomicBool>) {
    STOP.with(|s| *s.borrow_mut() = Some(flag));
}
pub fn cancelled() -> bool {
    STOP.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Acquire))
    })
}
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
fn public(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            ip.octets(),
            [0 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18 | 19, ..]
        )
}
pub fn public_request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
) -> Result<Response, String> {
    transfer(url, method, headers, body, limit, timeout_secs, false)
}
pub fn request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
) -> Result<Response, String> {
    transfer(url, method, headers, body, limit, timeout_secs, true)
}
fn transfer(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
    provider: bool,
) -> Result<Response, String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let bad = "invalid_service_url";
    let (scheme, rest) = url.split_once("://").ok_or(bad)?;
    if url.len() > 16384
        || url.contains(|c: char| c.is_control() || c.is_whitespace() || c == '\\')
        || !matches!(scheme, "http" | "https")
    {
        return Err(bad.into());
    }
    let authority = rest.split(['/', '?', '#']).next().ok_or(bad)?;
    let default = if scheme == "https" { 443 } else { 80 };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| bad)?),
        None => (authority, default),
    };
    let ip = if provider && host == "127.0.0.1" && port >= 1024 && port != 3120 {
        Ipv4Addr::LOCALHOST
    } else {
        if (provider && port != default || !provider && !matches!(port, 80 | 443 | 8080 | 8443))
            || (provider && scheme != "https")
            || !host.contains('.')
            || host.len() > 253
            || !host.split('.').all(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(bad.into());
        }
        let mut addrs = (host, port)
            .to_socket_addrs()
            .map_err(|_| "service_dns_failed")?
            .filter_map(|a| match a.ip() {
                std::net::IpAddr::V4(ip) => Some(ip),
                _ => None,
            });
        let first = addrs.next().ok_or("service_dns_failed")?;
        if !public(first) || addrs.any(|a| !public(a)) {
            return Err("non_public_address".into());
        }
        first
    };
    if !matches!(method, "GET" | "POST" | "HEAD")
        || headers.iter().any(|(k, v)| {
            k.is_empty()
                || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || v.contains(['\r', '\n', '\0'])
                || matches!(
                    k.to_ascii_lowercase().as_str(),
                    "host" | "content-length" | "transfer-encoding" | "proxy-authorization"
                )
        })
    {
        return Err("invalid_service_request".into());
    }
    let mut result = Response {
        status: 0,
        headers: vec![],
        body: vec![],
    };
    let mut header_size = 0;
    let mut overflow = false;
    let mut h = Easy::new();
    let run = (|| -> Result<u32, curl::Error> {
        h.url(url)?;
        h.proxy("")?;
        h.follow_location(false)?;
        h.connect_timeout(Duration::from_secs(8))?;
        h.timeout(Duration::from_secs(timeout_secs.clamp(1, 180)))?;
        h.accept_encoding("")?;
        let mut destination = List::new();
        destination.append(&format!("::{ip}:{port}"))?;
        h.connect_to(destination)?;
        let mut list = List::new();
        for (k, v) in headers {
            list.append(&format!("{k}: {v}"))?;
        }
        h.http_headers(list)?;
        if method == "POST" {
            h.post(true)?;
            h.post_fields_copy(body)?
        } else if method == "HEAD" {
            h.nobody(true)?
        }
        h.progress(true)?;
        {
            let mut t = h.transfer();
            t.progress_function(|_, _, _, _| !cancelled())?;
            t.header_function(|line| {
                header_size += line.len();
                if header_size > 65536 {
                    return false;
                }
                if line.starts_with(b"HTTP/") {
                    result.headers.clear()
                } else if let Some((k, v)) = String::from_utf8_lossy(line).split_once(':') {
                    result
                        .headers
                        .push((k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                }
                true
            })?;
            t.write_function(|chunk| {
                if result.body.len() + chunk.len() > limit.min(64 * 1024 * 1024) {
                    overflow = true;
                    return Ok(0);
                }
                result.body.extend_from_slice(chunk);
                Ok(chunk.len())
            })?;
            t.perform()?;
        }
        h.response_code()
    })();
    result.status = run.map_err(|e| {
        if cancelled() {
            "cancelled"
        } else if overflow || header_size > 65536 {
            "service_response_too_large"
        } else if e.is_operation_timedout() {
            "service_timeout"
        } else {
            "service_transport_failed"
        }
    })? as u16;
    Ok(result)
}
