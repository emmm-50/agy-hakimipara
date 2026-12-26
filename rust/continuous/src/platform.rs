//! Opt-in OneBot v11 transport for isolated loopback peers. Only host-owned
//! effects are accepted. No arbitrary action endpoint, proxy or credential discovery.
pub(crate) mod admin;
mod cq;
mod delivery;
mod health;
mod inline;
mod picture;
mod query;
pub(crate) use query::MediaReader;
mod socket;

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;
type Cancel = Arc<AtomicBool>;
type Emit = dyn Fn(Value) + Send + Sync + 'static;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const POLL: Duration = Duration::from_millis(25);

struct Shared {
    expected_id: Option<u64>,
    stop: AtomicBool,
    emit: Box<Emit>,
    peers: Mutex<BTreeMap<u64, mpsc::SyncSender<delivery::Call>>>,
    sequence: AtomicU64,
    timeout: Duration,
    http: Option<String>,
    auth: Option<String>,
    health: Mutex<health::Health>,
    inline: Mutex<inline::Store>,
    silence_ms: u64,
}
fn account_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            let raw = value.as_str()?;
            if raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            raw.parse().ok()
        })
        .filter(|id| *id > 0)
}

impl Shared {
    fn header_matches(&self, headers: &tungstenite::http::HeaderMap) -> bool {
        self.expected_id.is_none_or(|expected| {
            headers
                .get_all("x-self-id")
                .iter()
                .all(|h| h.to_str().ok().and_then(|v| v.parse::<u64>().ok()) == Some(expected))
        })
    }

    fn matches_account(&self, frame: &Value) -> bool {
        self.expected_id.is_none_or(|expected| {
            frame
                .get("self_id")
                .is_none_or(|v| account_id(v) == Some(expected))
        })
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn next(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed)
    }
    fn wait(&self, d: Duration, cancel: &AtomicBool) -> bool {
        let until = Instant::now() + d;
        while !self.stopped() && !cancel.load(Ordering::Acquire) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            thread::sleep(left.min(POLL));
        }
        false
    }
}

fn path_ok(path: &str) -> bool {
    path.len() <= 256
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b))
}

// Parse and reconstruct the origin before handing it to either client.
// Deliberately exclude userinfo, DNS names, queries and redirect targets.
fn endpoint(raw: &str, scheme: &str) -> Result<(SocketAddrV4, String)> {
    let rest = raw
        .strip_prefix(scheme)
        .and_then(|s| s.strip_prefix("://127.0.0.1:"))
        .ok_or("invalid_platform_url")?;
    let (port, path) = rest.split_once('/').unwrap_or((rest, ""));
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p >= 1024 && *p != 3120)
        .ok_or("invalid_platform_port")?;
    if !path_ok(path) {
        return Err("invalid_platform_path");
    }
    let addr = SocketAddrV4::new(LOCAL, port);
    Ok((addr, format!("{scheme}://{addr}/{path}")))
}

struct Job {
    query_id: Option<u64>,
    turn: String,
    cancel: Cancel,
    thread: JoinHandle<()>,
}
struct Jobs {
    active: Vec<Job>,
    seen: HashMap<(String, String), Instant>,
}
pub(crate) struct Platform {
    shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
    jobs: Mutex<Jobs>,
    info: Value,
}

impl Platform {
    pub(crate) fn start(
        config: &Value,
        self_id: &Value,
        managed_live: bool,
        console_relay: Option<u16>,
        emit: impl Fn(Value) + Send + Sync + 'static,
    ) -> Result<Self> {
        let cfg = config.as_object().ok_or("invalid_platform_config")?;
        if cfg.keys().any(|k| {
            !matches!(
                k.as_str(),
                "_auth"
                    | "mode"
                    | "wsUrl"
                    | "httpUrl"
                    | "reversePath"
                    | "reversePort"
                    | "silenceWarnMs"
                    | "requestTimeoutMs"
                    | "enabled"
            )
        }) || config["enabled"] == false
        {
            return Err("invalid_platform_config");
        }
        let auth = match cfg.get("_auth") {
            None => None,
            Some(v) => {
                let raw = v
                    .as_str()
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic())
                    })
                    .ok_or("invalid_platform_auth")?;
                Some(format!("Bearer {raw}"))
            }
        };
        let mode = config["mode"].as_str().unwrap_or("ws-reverse");
        if !matches!(mode, "ws" | "ws-reverse" | "hybrid") {
            return Err("invalid_platform_mode");
        }
        let url = |k: &str, scheme| -> Result<_> {
            match cfg.get(k) {
                None => Ok(None),
                Some(v) => endpoint(v.as_str().ok_or("invalid_platform_url")?, scheme).map(Some),
            }
        };
        let ws = url("wsUrl", "ws")?;
        let http = url("httpUrl", "http")?.map(|(_, s)| s.trim_end_matches('/').to_owned());
        if (mode == "ws" && ws.is_none())
            || (mode == "ws-reverse" && ws.is_some())
            || (mode == "hybrid") != http.is_some()
        {
            return Err("invalid_platform_mode");
        }
        let base = config["reversePath"]
            .as_str()
            .unwrap_or("/onebot/v11/ws")
            .trim_matches('/');
        if !path_ok(base) || base.is_empty() {
            return Err("invalid_platform_path");
        }
        let base = format!("/{base}");
        let listener = if ws.is_none() {
            let n = cfg
                .get("reversePort")
                .map_or(Some(0), Value::as_u64)
                .filter(|p| {
                    *p == 0
                        || (1024..=65535).contains(p)
                            && (*p != 3120
                                || managed_live
                                    && mode == "ws-reverse"
                                    && account_id(self_id).is_some())
                })
                .ok_or("invalid_platform_port")?;
            let listener =
                TcpListener::bind((LOCAL, n as u16)).map_err(|_| "platform_bind_failed")?;
            listener
                .set_nonblocking(true)
                .map_err(|_| "platform_bind_failed")?;
            Some(listener)
        } else {
            None
        };
        let port = listener
            .as_ref()
            .and_then(|l| l.local_addr().ok())
            .map(|a| a.port())
            .or_else(|| ws.as_ref().map(|(a, _)| a.port()));
        let info = json!({"mode":mode,"host":"127.0.0.1","port":port,"reversePath":base});
        let expected_id = account_id(self_id);
        if expected_id.is_none() && self_id != "" {
            return Err("invalid_self_id");
        }
        let shared = Arc::new(Shared {
            expected_id,
            stop: AtomicBool::new(false),
            emit: Box::new(emit),
            peers: Mutex::new(BTreeMap::new()),
            sequence: AtomicU64::new(1),
            timeout: Duration::from_millis(
                config["requestTimeoutMs"]
                    .as_u64()
                    .unwrap_or(20_000)
                    .clamp(100, 30_000),
            ),
            http,
            auth,
            health: Mutex::new(health::Health::default()),
            inline: Mutex::new(inline::Store::default()),
            silence_ms: config["silenceWarnMs"]
                .as_u64()
                .filter(|v| *v > 0)
                .unwrap_or(600_000)
                .max(60_000),
        });
        let owner = shared.clone();
        let supervisor = thread::Builder::new()
            .name("onebot-loopback".into())
            .spawn(move || {
                if let Some((addr, url)) = ws {
                    socket::forward(owner, addr, &url);
                } else if let Some(l) = listener {
                    socket::reverse(owner, l, base, console_relay);
                }
            })
            .map_err(|_| "platform_thread_failed")?;
        Ok(Self {
            shared,
            supervisor: Some(supervisor),
            jobs: Mutex::new(Jobs {
                active: vec![],
                seen: HashMap::new(),
            }),
            info,
        })
    }
    pub(crate) fn info(&self) -> Value {
        let mut info = self.info.clone();
        info["connections"] = self.health()["connections"].clone();
        info
    }
    pub(crate) fn cancel(&self, turn_id: &str) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in &jobs.active {
                if job.turn == turn_id {
                    job.cancel.store(true, Ordering::Release);
                }
            }
        }
    }
    pub(crate) fn effect(&self, effect: &Value) -> Result<bool> {
        match effect["type"].as_str() {
            Some("cancelled") => {
                if let Some(id) = effect["turnId"].as_str() {
                    self.cancel(id);
                }
                return Ok(false);
            }
            Some("send" | "toolSend") => (),
            _ => return Ok(false),
        }
        let batch = delivery::Batch::parse(effect)?;
        let mut jobs = self.jobs.lock().map_err(|_| "platform_closed")?;
        let id = (batch.turn.clone(), batch.send_id.clone());
        jobs.seen
            .retain(|_, t| t.elapsed() < Duration::from_secs(16 * 60));
        if jobs.seen.contains_key(&id) {
            return Ok(true);
        }
        jobs.active.retain(|j| !j.thread.is_finished());
        if jobs.active.len() >= 32 || jobs.seen.len() >= 65536 {
            return Err("platform_busy");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let owner = self.shared.clone();
        let turn = batch.turn.clone();
        let thread = thread::Builder::new()
            .name("onebot-delivery".into())
            .spawn(move || batch.send(owner, signal))
            .map_err(|_| "platform_thread_failed")?;
        jobs.active.push(Job {
            query_id: None,
            turn,
            cancel,
            thread,
        });
        jobs.seen.insert(id, Instant::now());
        Ok(true)
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.supervisor.take() {
            let _ = t.join();
        }
        if let Ok(jobs) = self.jobs.get_mut() {
            for j in jobs.active.drain(..) {
                let _ = j.thread.join();
            }
        }
    }
}
