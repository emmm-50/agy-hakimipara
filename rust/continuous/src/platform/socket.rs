use super::delivery::Call;
use super::*;
use std::io::ErrorKind;
use std::net::TcpStream;
use tungstenite::{
    client::IntoClientRequest,
    handshake::{
        server::{Request, Response},
        HandshakeRole,
    },
    protocol::WebSocketConfig,
    HandshakeError, Message, WebSocket,
};

type Ws = WebSocket<TcpStream>;
fn limits() -> Option<WebSocketConfig> {
    Some(
        WebSocketConfig::default()
            .read_buffer_size(8192)
            .max_message_size(Some(2 * 1024 * 1024))
            .max_frame_size(Some(2 * 1024 * 1024)),
    )
}

// A bounded nonblocking handshake keeps shutdown independent of a silent peer.
fn finish<R: HandshakeRole>(
    owner: &Shared,
    mut result: std::result::Result<R::FinalResult, HandshakeError<R>>,
) -> Option<R::FinalResult> {
    let until = Instant::now() + Duration::from_secs(3);
    while !owner.stopped() && Instant::now() < until {
        match result {
            Ok(v) => return Some(v),
            Err(HandshakeError::Failure(_)) => break,
            Err(HandshakeError::Interrupted(pending)) => {
                thread::sleep(Duration::from_millis(5));
                result = pending.handshake();
            }
        }
    }
    None
}

fn dial(owner: &Shared, addr: SocketAddrV4, url: &str) -> Option<Ws> {
    let stream = TcpStream::connect_timeout(&addr.into(), Duration::from_millis(500)).ok()?;
    stream.set_nonblocking(true).ok()?;
    let mut request = url.into_client_request().ok()?;
    if let Some(auth) = &owner.auth {
        request
            .headers_mut()
            .insert("Authorization", auth.parse().ok()?);
    }
    let (ws, _) = finish(
        owner,
        tungstenite::client::client_with_config(request, stream, limits()),
    )?;
    Some(ws)
}

pub(super) fn forward(owner: Arc<Shared>, addr: SocketAddrV4, url: &str) {
    let mut delay = 1;
    while !owner.stopped() {
        if let Some(ws) = dial(&owner, addr, url) {
            delay = 1;
            serve(&owner, ws, true, true);
        } else if !owner.stopped() {
            owner.health.lock().unwrap().failed();
        }
        if !owner.wait(Duration::from_secs(delay), &owner.stop) {
            break;
        }
        delay = (delay * 2).min(30);
    }
}

fn incoming(owner: &Shared, stream: TcpStream, base: &str) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut api = true;
    let mut events = true;
    let callback = |req: &Request, res: Response| {
        let fail = |code: u16| {
            tungstenite::http::Response::builder()
                .status(code)
                .body(None)
                .unwrap()
        };
        let headers = req.headers();
        // Only non-browser clients on the explicitly selected listener.
        if headers.contains_key("origin")
            || headers.contains_key("cookie")
            || req.uri().query().is_some()
        {
            return Err(fail(403));
        }
        if headers.get("authorization").map(|v| v.as_bytes())
            != owner.auth.as_deref().map(str::as_bytes)
        {
            return Err(fail(401));
        }
        let path = req.uri().path().trim_end_matches('/');
        let Some(suffix) = path.strip_prefix(base) else {
            return Err(fail(404));
        };
        if !matches!(suffix, "" | "/universal" | "/event" | "/api") {
            return Err(fail(404));
        }
        let role = headers
            .get("x-client-role")
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(role.as_str(), "" | "event" | "api" | "universal") {
            return Err(fail(400));
        }
        api = role != "event" && suffix != "/event";
        events = role != "api" && suffix != "/api";
        if !api && !events {
            return Err(fail(400));
        }
        Ok(res)
    };
    if let Some(ws) = finish(
        owner,
        tungstenite::accept_hdr_with_config(stream, callback, limits()),
    ) {
        serve(owner, ws, api, events);
    }
}

pub(super) fn reverse(owner: Arc<Shared>, listener: TcpListener, base: String) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while !owner.stopped() {
        workers.retain(|w| !w.is_finished());
        match listener.accept() {
            Ok((stream, addr)) if addr.ip() == LOCAL && workers.len() < 8 => {
                let owner = owner.clone();
                let path = base.clone();
                if let Ok(t) = thread::Builder::new()
                    .name("onebot-peer".into())
                    .spawn(move || incoming(&owner, stream, &path))
                {
                    workers.push(t);
                }
            }
            Ok(_) => thread::sleep(POLL),
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(_) => break,
        }
    }
    for t in workers {
        let _ = t.join();
    }
}

fn dispatch(owner: &Shared, events: bool, pending: &mut HashMap<String, Call>, bytes: &[u8]) {
    let Ok(mut frame) = serde_json::from_slice::<Value>(bytes) else {
        return;
    };
    if let Some(kind) = frame["post_type"].as_str() {
        if events {
            owner.health.lock().unwrap().observe(&frame);
        }
        if events && matches!(kind, "message" | "notice") {
            let op = kind.to_owned();
            cq::normalize(&mut frame, 0);
            (owner.emit)(json!({"op":op,"event":frame}));
        }
    } else if let Some(call) = frame["echo"].as_str().and_then(|echo| pending.remove(echo)) {
        if Instant::now() < call.deadline && !call.cancel.load(Ordering::Acquire) {
            let _ = call.reply.try_send(delivery::receipt(&frame));
        }
    }
}

// One socket owner, one pending set. A new connection cannot inherit or
// resolve any outstanding calls on its predecessor.
fn serve(owner: &Shared, mut ws: Ws, api: bool, events: bool) {
    let stream = ws.get_mut();
    if stream.set_nonblocking(false).is_err()
        || stream.set_read_timeout(Some(POLL)).is_err()
        || stream
            .set_write_timeout(Some(Duration::from_millis(500)))
            .is_err()
    {
        return;
    }
    let (tx, rx) = mpsc::sync_channel::<Call>(32);
    let id = owner.next();
    if api {
        owner.peers.lock().unwrap().insert(id, tx);
    }
    owner.health.lock().unwrap().opened();
    let mut pending = HashMap::<String, Call>::new();
    let mut ping = Instant::now();
    let mut last = ping;
    'read: while !owner.stopped() {
        let now = Instant::now();
        pending.retain(|_, c| now < c.deadline && !c.cancel.load(Ordering::Acquire));
        for call in rx.try_iter() {
            if owner.stopped()
                || call.cancel.load(Ordering::Acquire)
                || Instant::now() >= call.deadline
            {
                continue;
            }
            if ws.send(Message::text(call.packet.to_string())).is_err() {
                break 'read;
            }
            pending.insert(call.packet["echo"].as_str().unwrap().to_owned(), call);
        }
        if last.elapsed() >= Duration::from_secs(90) {
            break;
        }
        if ping.elapsed() >= Duration::from_secs(25) {
            if ws.send(Message::Ping(Default::default())).is_err() {
                break;
            }
            ping = Instant::now();
        }
        match ws.read() {
            Ok(Message::Close(_)) => break,
            Ok(msg) => {
                last = Instant::now();
                if msg.is_text() || msg.is_binary() {
                    dispatch(owner, events, &mut pending, &msg.into_data());
                }
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                ()
            }
            Err(_) => break,
        }
    }
    if api {
        owner.peers.lock().unwrap().remove(&id);
    }
    owner.health.lock().unwrap().closed();
    drop(rx);
    drop(pending);
    let _ = ws.close(None);
    let _ = ws.flush();
}
