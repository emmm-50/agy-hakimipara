//! The original UI consumes an init snapshot, then live state changes.
//! Never forward the host's transport effects, model text or internal IDs.
use super::{api, Endpoint};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tiny_http::Request;

pub(super) const MIME: &str = "text/event-stream; charset=utf-8";
#[derive(Default)]
pub(super) struct Streams(Mutex<VecDeque<Weak<AtomicBool>>>);
impl Streams {
    fn open(&self) -> io::Result<Arc<AtomicBool>> {
        let mut slots = self
            .0
            .lock()
            .map_err(|_| io::Error::other("stream_unavailable"))?;
        slots.retain(|s| s.strong_count() > 0);
        if slots.len() >= 2 {
            if let Some(old) = slots.pop_front().and_then(|s| s.upgrade()) {
                old.store(false, Ordering::Release);
            }
        }
        let active = Arc::new(AtomicBool::new(true));
        slots.push_back(Arc::downgrade(&active));
        Ok(active)
    }
}
fn chunk(out: &mut impl Write, text: &str) -> io::Result<()> {
    write!(out, "{:x}\r\n{text}\r\n", text.len())?;
    out.flush()
}
fn sessions(raw: &str) -> io::Result<BTreeMap<String, bool>> {
    let value = serde_json::from_str::<Value>(raw)?;
    let rows = value["status"]["sessions"]
        .as_array()
        .ok_or_else(|| io::Error::other("invalid_snapshot"))?;
    Ok(rows
        .iter()
        .filter_map(|row| Some((row["key"].as_str()?.to_owned(), row["running"].as_bool()?)))
        .collect())
}
impl Endpoint {
    pub(super) fn live(&self, req: Request, initial: &str) -> io::Result<()> {
        let (_, mut query) = api::parse(req.url()).map_err(io::Error::other)?;
        query.as_object_mut().unwrap().remove("token");
        let active = self.streams.open()?;
        let mut previous = sessions(initial)?;
        // tiny_http's automatic chunk encoder buffers small events. Flush each
        // HTTP/1.1 chunk explicitly so the first snapshot arrives immediately.
        let mut out = req.into_writer();
        write!(out,"HTTP/1.1 200 OK\r\nContent-Type: {MIME}\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nTransfer-Encoding: chunked\r\n\r\n")?;
        chunk(&mut out, &format!("event: init\ndata: {initial}\n\n"))?;
        let mut last_ping = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            if !active.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
                break;
            }
            let (code, data) = api::dispatch(
                &self.handle,
                "GET",
                "/api/live/status",
                query.clone(),
                json!({}),
            );
            if code != 200 {
                break;
            }
            let current = sessions(&data)?;
            if current != previous {
                // A revoked scope must disappear silently. Only a new approved
                // snapshot is emitted when the list of visible keys changes.
                if !current.keys().eq(previous.keys()) {
                    chunk(&mut out, &format!("event: init\ndata: {data}\n\n"))?;
                }
                for (key, running) in &current {
                    if previous.get(key).copied().unwrap_or(false) == *running {
                        continue;
                    }
                    let event = json!({"key":key,"type":if *running{"turn_start"}else{"turn_end"},
                        "ts":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64});
                    chunk(&mut out, &format!("event: live\ndata: {event}\n\n"))?;
                }
                previous = current;
            }
            if last_ping.elapsed() >= Duration::from_secs(15) {
                chunk(&mut out, ": ping\n\n")?;
                last_ping = Instant::now();
            }
        }
        chunk(&mut out, "")
    }
}
