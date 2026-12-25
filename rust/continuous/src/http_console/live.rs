//! Bounded subscriptions to actual runtime transitions. Never copy a model
//! record, message body, delivery plan or correlation ID into the event queue.
use super::{api, respond, Console, Endpoint, JSON};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tiny_http::Request;

pub(super) const MIME: &str = "text/event-stream; charset=utf-8";
struct Event {
    key: String,
    frame: String,
}
struct Sink {
    key: Option<String>,
    active: Weak<AtomicBool>,
    tx: SyncSender<Arc<Event>>,
}
#[derive(Default)]
pub(super) struct Streams(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    slots: VecDeque<Sink>,
    active: HashMap<String, u64>,
    next: u64,
}
impl Registry {
    // The frontend indexes cards by turnId. Use an independent presentation
    // ordinal, never the receipt that authorizes requests on the host.
    fn card(&mut self, key: &str, kind: &str) -> u64 {
        let current = self
            .active
            .get(key)
            .copied()
            .filter(|_| kind != "turn_start");
        let id = current.unwrap_or_else(|| {
            self.next += 1;
            self.active.insert(key.to_owned(), self.next);
            self.next
        });
        if matches!(kind, "turn_end" | "turn_aborted" | "turn_error") {
            self.active.remove(key);
        }
        id
    }
}
impl Streams {
    fn open(&self, key: Option<String>) -> io::Result<(Arc<AtomicBool>, Receiver<Arc<Event>>)> {
        let mut registry = self
            .0
            .lock()
            .map_err(|_| io::Error::other("stream_unavailable"))?;
        let slots = &mut registry.slots;
        slots.retain(|s| s.active.strong_count() > 0);
        if slots.len() >= 2 {
            if let Some(old) = slots.pop_front().and_then(|s| s.active.upgrade()) {
                old.store(false, Ordering::Release);
            }
        }
        let (tx, rx) = sync_channel(256);
        let active = Arc::new(AtomicBool::new(true));
        slots.push_back(Sink {
            key,
            active: Arc::downgrade(&active),
            tx,
        });
        Ok((active, rx))
    }
}

impl Console {
    pub(crate) fn revoke(&self) {
        if let Ok(mut registry) = self.streams.0.lock() {
            registry.active.clear();
            for sink in registry.slots.drain(..) {
                if let Some(active) = sink.active.upgrade() {
                    active.store(false, Ordering::Release);
                }
            }
        }
    }
    pub(crate) fn publish(&self, key: &str, kind: &str, now: i64, delta: Option<&str>) {
        let Ok(mut registry) = self.streams.0.lock() else {
            return;
        };
        if key.is_empty() {
            return;
        }
        let mut body = json!({"ts":now,"key":key,"type":kind});
        match kind {
            "turn_start" | "turn_end" | "turn_error" | "turn_progress" | "tool_call"
            | "tool_result" => {}
            "turn_aborted" => {
                body["type"] = "turn_end".into();
                body["status"] = "ABORTED".into();
            }
            "text_delta" => {
                let Some(s) = delta.filter(|s| !s.is_empty()) else {
                    return;
                };
                let n = s.encode_utf16().count();
                body["chars"] = n.into();
                body["delta"] = format!("[已生成 {n} 字符]").into();
            }
            _ => return,
        }
        let id = registry.card(key, kind);
        if registry.slots.is_empty() {
            return;
        }
        body["turnId"] = format!("ui-{id}").into();
        let event = Arc::new(Event {
            key: key.to_owned(),
            frame: format!("event: live\ndata: {body}\n\n"),
        });
        registry.slots.retain(|sink| {
            let Some(active) = sink.active.upgrade() else {
                return false;
            };
            if sink.key.as_deref().is_some_and(|k| k != key) {
                return true;
            }
            // Drop a stalled stream instead of blocking the session owner.
            if sink.tx.try_send(event.clone()).is_err() {
                active.store(false, Ordering::Release);
                return false;
            }
            true
        });
    }
}
fn chunk(out: &mut impl Write, text: &str) -> io::Result<()> {
    write!(out, "{:x}\r\n{text}\r\n", text.len())?;
    out.flush()
}
impl Endpoint {
    pub(super) fn live(&self, req: Request) -> io::Result<()> {
        let (_, mut query) = api::parse(req.url()).map_err(io::Error::other)?;
        query.as_object_mut().unwrap().remove("token");
        let target = ["key", "scope", "sessionKey"]
            .iter()
            .find_map(|k| query[*k].as_str().filter(|s| !s.is_empty()))
            .map(str::to_owned);
        // Subscribe before taking the initial snapshot: a fast turn can start
        // and finish while that read is queued behind the owner.
        let (active, rx) = self.streams.open(target.clone())?;
        let status = |q| api::dispatch(&self.handle, "GET", "/api/live/status", q, json!({}));
        let (code, initial) = status(query.clone());
        if code != 200 {
            respond(req, (code, initial), JSON);
            return Ok(());
        }
        if !active.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut authorized = HashSet::new();
        if let Some(key) = target {
            authorized.insert(key);
        }
        // tiny_http's automatic encoder buffers small events. Flush each
        // HTTP/1.1 chunk explicitly so the first snapshot arrives immediately.
        let mut out = req.into_writer();
        write!(out,"HTTP/1.1 200 OK\r\nContent-Type: {MIME}\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nTransfer-Encoding: chunked\r\n\r\n")?;
        chunk(&mut out, &format!("event: init\ndata: {initial}\n\n"))?;
        let mut ping = Instant::now() + Duration::from_secs(15);
        while active.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire) {
            if Instant::now() >= ping {
                if status(query.clone()).0 != 200 {
                    break;
                }
                chunk(&mut out, ": ping\n\n")?;
                ping = Instant::now() + Duration::from_secs(15);
            }
            match rx.recv_timeout(ping.saturating_duration_since(Instant::now())) {
                Ok(event) => {
                    // Unfiltered streams must still pass policy for every
                    // newly observed key. Configure revokes the entire stream.
                    if !authorized.contains(&event.key) {
                        if status(json!({"key":event.key})).0 != 200 {
                            continue;
                        }
                        authorized.insert(event.key.clone());
                    }
                    if !active.load(Ordering::Acquire) {
                        break;
                    }
                    chunk(&mut out, &event.frame)?;
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => continue,
            }
        }
        chunk(&mut out, "")
    }
}
