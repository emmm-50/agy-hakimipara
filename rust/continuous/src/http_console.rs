//! Opt-in local console. The bootstrap secret lives only for this listener.
pub(crate) mod api;
pub(crate) mod assets;
mod live;
mod portable;
use crate::runtime::Handle;
use serde_json::{json, Value};
use std::{
    io::Read,
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use tiny_http::{Header, Request, Response, Server};

pub(crate) fn random_hex<const N: usize>() -> Result<String, &'static str> {
    let mut bytes = [0u8; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| "random_unavailable")?;
    Ok(bytes.into_iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) struct Console {
    info: Value,
    relay: Option<u16>,
    streams: Arc<live::Streams>,
    stop: Arc<AtomicBool>,
    listener: Option<thread::JoinHandle<()>>,
}
struct Endpoint {
    authority: String,
    secret: String,
    stop: Arc<AtomicBool>,
    handle: Handle,
    streams: Arc<live::Streams>,
}
impl Console {
    pub(crate) fn start(
        config: &Value,
        handle: Handle,
        shared: Option<u16>,
    ) -> Result<Self, &'static str> {
        if config.get("port").is_some_and(|p| p != shared.unwrap_or(0))
            || config.get("host").is_some_and(|h| h != "127.0.0.1")
        {
            return Err("loopback_required");
        }
        let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| "console_bind_failed")?;
        let addr = socket.local_addr().map_err(|_| "console_bind_failed")?;
        if addr.port() == 3120 {
            return Err("reserved_port");
        }
        let relay = shared.map(|_| addr.port());
        let mut addr = addr;
        let secret = if let Some(port) = shared {
            addr.set_port(port);
            crate::standalone::console_secret()?
        } else {
            random_hex::<32>()?
        };
        let info = json!({"url":format!("http://{addr}/?token={secret}"),"port":addr.port()});
        let stop = Arc::new(AtomicBool::new(false));
        let streams = Arc::new(live::Streams::default());
        let endpoint = Arc::new(Endpoint {
            authority: addr.to_string(),
            secret,
            stop: stop.clone(),
            handle,
            streams: streams.clone(),
        });
        let server = Server::from_listener(socket, None).map_err(|_| "console_bind_failed")?;
        let listener = thread::Builder::new()
            .name("console-loopback".into())
            .spawn(move || {
                let busy = Arc::new(AtomicUsize::new(0));
                while !endpoint.stop.load(Ordering::Acquire) {
                    let req = match server.recv_timeout(Duration::from_millis(100)) {
                        Ok(Some(r)) => r,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    if busy.load(Ordering::Acquire) >= 16 {
                        respond(req, api::error(503, "console_busy"), JSON);
                        continue;
                    }
                    busy.fetch_add(1, Ordering::Relaxed);
                    let active = busy.clone();
                    let ep = endpoint.clone();
                    if thread::Builder::new()
                        .spawn(move || {
                            ep.serve(req);
                            active.fetch_sub(1, Ordering::Release);
                        })
                        .is_err()
                    {
                        busy.fetch_sub(1, Ordering::Release);
                    }
                }
            })
            .map_err(|_| "console_thread_failed")?;
        Ok(Self {
            info,
            relay,
            streams,
            stop,
            listener: Some(listener),
        })
    }
    pub(crate) fn relay(&self) -> Option<u16> {
        self.relay
    }
    pub(crate) fn port(&self) -> u16 {
        self.info["port"].as_u64().unwrap() as u16
    }
    pub(crate) fn info(&self) -> Value {
        self.info.clone()
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.revoke();
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}
const JSON: &str = "application/json; charset=utf-8";
fn respond(req: Request, (code, data): api::Reply, mime: &str) {
    let mut response = Response::from_data(data.into_bytes()).with_status_code(code);
    for (name,value) in [("Content-Type",mime),("Cache-Control","no-store"),("Referrer-Policy","no-referrer"),("X-Content-Type-Options","nosniff"),("X-Frame-Options","DENY"),("Content-Security-Policy","default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")]{
        response=response.with_header(Header::from_bytes(name,value).unwrap());
    }
    let _ = req.respond(response);
}
fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().trim())
}
impl Endpoint {
    fn serve(&self, mut req: Request) {
        let (result, mime) = self.route(&mut req);
        if mime == live::MIME {
            let _ = self.live(req);
        } else {
            respond(req, result, mime);
        }
    }
    fn route(&self, req: &mut Request) -> (api::Reply, &'static str) {
        let fail = |code, why| (api::error(code, why), JSON);
        if self.stop.load(Ordering::Acquire) {
            return fail(503, "console_stopped");
        }
        for name in [
            "host",
            "origin",
            "content-type",
            "x-console-token",
            "content-length",
        ] {
            if req.headers().iter().filter(|h| h.field.equiv(name)).count() > 1 {
                return fail(400, "duplicate_header");
            }
        }
        if header(req, "host") != Some(&self.authority)
            || header(req, "origin").is_some_and(|v| v != format!("http://{}", self.authority))
            || [
                "x-agent-token",
                "x-agent-call",
                "x-sidecar-token",
                "authorization",
            ]
            .iter()
            .any(|name| header(req, name).is_some())
        {
            return fail(403, "console_denied");
        }
        let method = req.method().as_str().to_owned();
        let raw = req.url().to_owned();
        let Ok((path, mut query)) = api::parse(&raw) else {
            return fail(400, "invalid_url");
        };
        if path.starts_with("/api/system/update") {
            return fail(403, "online_updates_disabled");
        }
        if method == "GET" {
            if let Some((_, js)) = assets::VIEWS.iter().find(|(p, _)| *p == path) {
                return ((200, (*js).into()), "application/javascript; charset=utf-8");
            }
            if matches!(path, "/favicon.ico" | "/apple-touch-icon.png") {
                return ((204, String::new()), "image/x-icon");
            }
        }
        let query_token = query.as_object_mut().unwrap().remove("token");
        // A full page refresh cannot set the API header. Only a direct navigation
        // in this tab may retry the original URL, once, with its temporary token.
        if method == "GET"
            && matches!(path, "/" | "/index.html" | "/console.html")
            && query_token.is_none()
            && header(req, "x-console-token").is_none()
            && header(req, "sec-fetch-dest") == Some("document")
            && matches!(header(req, "sec-fetch-site"), Some("same-origin" | "none"))
        {
            return (
                (
                    401,
                    r#"<!doctype html><meta charset="utf-8"><title>控制台授权</title>
请使用当前独立运行时提供的控制台地址重新打开。
<script>
try {
  const token=sessionStorage.getItem('consoleToken');
  if(token){
    sessionStorage.removeItem('consoleToken');
    location.replace(location.pathname+'?token='+encodeURIComponent(token)+location.hash);
  }
} catch {}
</script>"#
                        .into(),
                ),
                "text/html; charset=utf-8",
            );
        }
        let supplied = query_token
            .as_ref()
            .and_then(Value::as_str)
            .or_else(|| header(req, "x-console-token"))
            .unwrap_or_default();
        if supplied.len() != self.secret.len()
            || supplied
                .bytes()
                .zip(self.secret.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                != 0
        {
            return fail(401, "unauthorized");
        }
        if method == "GET" && matches!(path, "/" | "/index.html" | "/console.html") {
            return ((200, (*assets::PAGE).into()), "text/html; charset=utf-8");
        }
        let body = match method.as_str() {
            "GET" => json!({}),
            "POST" => {
                if !header(req, "content-type").is_some_and(|s| {
                    s.split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("application/json")
                }) {
                    return fail(415, "json_required");
                }
                const LIMIT: usize = 1024 * 1024;
                if req.body_length().is_some_and(|n| n > LIMIT) {
                    return fail(413, "body_too_large");
                }
                let mut data = Vec::new();
                if req
                    .as_reader()
                    .take(LIMIT as u64 + 1)
                    .read_to_end(&mut data)
                    .is_err()
                {
                    return fail(400, "invalid_body");
                }
                if data.len() > LIMIT {
                    return fail(413, "body_too_large");
                }
                let Ok(v) = serde_json::from_slice(&data) else {
                    return fail(400, "invalid_json");
                };
                v
            }
            _ => return fail(405, "method_not_allowed"),
        };
        if self.stop.load(Ordering::Acquire) {
            return fail(503, "console_stopped");
        }
        if path == "/api/live/stream" && method == "GET" {
            if query["v"] != "2" {
                return fail(401, "legacy_stream_retired");
            }
            return ((200, String::new()), live::MIME);
        }
        (
            api::dispatch(&self.handle, &method, path, query, body),
            JSON,
        )
    }
}
