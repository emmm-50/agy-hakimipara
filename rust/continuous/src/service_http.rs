//! No inherited proxy, cookie jar or redirects. Pin the checked address for
//! the connection while preserving the original TLS host and certificate.
use std::{
    cell::RefCell,
    io::Read,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use ureq::{
    config::{Config, IpFamily},
    http::{Request, Uri},
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
    Agent,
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
                | [168, 63, 129, 16] // Azure platform service, also blocked by safe-fetch.js.
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18 | 19, ..]
        )
}
#[derive(Debug)]
struct Destination {
    local: bool,
}
impl Resolver for Destination {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addrs = DefaultResolver::default().resolve(uri, config, timeout)?;
        if cancelled()
            || addrs.iter().any(|addr| match addr {
                SocketAddr::V4(v) if self.local => {
                    *v.ip() != Ipv4Addr::LOCALHOST || v.port() < 1024 || v.port() == 3120
                }
                SocketAddr::V4(v) => !public(*v.ip()),
                _ => true,
            })
        {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addrs)
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Mode {
    Binary,
    Text,
    Provider,
}

/// Bound decoded text by code points, independently from the strict byte
/// limit used for binary media and provider JSON.
pub fn public_text(
    url: &str,
    headers: &[(&str, &str)],
    max_chars: usize,
) -> Result<Response, String> {
    transfer(url, "GET", headers, &[], max_chars, 20, Mode::Text)
}

pub fn public_request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
) -> Result<Response, String> {
    transfer(
        url,
        method,
        headers,
        body,
        limit,
        timeout_secs,
        Mode::Binary,
    )
}
pub fn request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
) -> Result<Response, String> {
    transfer(
        url,
        method,
        headers,
        body,
        limit,
        timeout_secs,
        Mode::Provider,
    )
}
fn transfer(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: usize,
    timeout_secs: u64,
    mode: Mode,
) -> Result<Response, String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let provider = mode == Mode::Provider;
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
    let local = provider && host == "127.0.0.1" && port >= 1024 && port != 3120;
    if !local {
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
        if host.parse::<Ipv4Addr>().is_ok_and(|ip| !public(ip)) {
            return Err("non_public_address".into());
        }
    }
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
    let config = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .ip_family(IpFamily::Ipv4Only)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_secs.clamp(1, 180))))
        .timeout_resolve(Some(Duration::from_secs(5)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .build();
    let agent = Agent::with_parts(config, DefaultConnector::default(), Destination { local });
    let mut req = Request::builder().uri(url).method(method);
    for (k, v) in headers {
        req = req.header(*k, *v)
    }
    let mut response = if method == "POST" {
        agent.run(req.body(body).map_err(|_| "invalid_service_request")?)
    } else {
        agent.run(req.body(()).map_err(|_| "invalid_service_request")?)
    }
    .map_err(|e| match e {
        _ if cancelled() => "cancelled",
        ureq::Error::Timeout(_) => "service_timeout",
        ureq::Error::HostNotFound => "service_address_unavailable",
        _ => "service_transport_failed",
    })?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().into(), v.to_str().ok()?.into())))
        .collect();
    // Redirects are handled by the caller after validating each Location.
    // Never consume a redirect body: it may be arbitrarily long or stalled.
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Ok(Response {
            status,
            headers,
            body: Vec::new(),
        });
    }
    let mut reader = response.body_mut().as_reader();
    let mut chunk = [0; 16384];
    let mut bytes = Vec::new();
    let mut counted = 0;
    let mut chars = 0;
    let max_bytes = if mode == Mode::Text {
        limit.saturating_mul(4)
    } else {
        limit
    }
    .min(64 * 1024 * 1024);
    loop {
        if cancelled() {
            return Err("cancelled".into());
        }
        let n = reader
            .read(&mut chunk)
            .map_err(|_| "service_transport_failed")?;
        if n == 0 {
            break;
        }
        if mode != Mode::Text && bytes.len() + n > max_bytes {
            return Err("service_response_too_large".into());
        }
        bytes.extend_from_slice(&chunk[..n.min(max_bytes - bytes.len())]);
        if mode == Mode::Text {
            // UTF-8 characters may straddle reads. Count complete prefixes only;
            // malformed sequences consume one replacement character each.
            while counted < bytes.len() {
                let tail = &bytes[counted..];
                match std::str::from_utf8(tail) {
                    Ok(s) => {
                        chars += s.chars().count();
                        counted = bytes.len();
                    }
                    Err(e) => {
                        chars += std::str::from_utf8(&tail[..e.valid_up_to()])
                            .unwrap()
                            .chars()
                            .count();
                        counted += e.valid_up_to();
                        let Some(len) = e.error_len() else { break };
                        counted += len;
                        chars += 1;
                    }
                }
            }
            if chars >= limit || bytes.len() == max_bytes {
                break;
            }
        }
    }
    Ok(Response {
        status,
        headers,
        body: bytes,
    })
}
