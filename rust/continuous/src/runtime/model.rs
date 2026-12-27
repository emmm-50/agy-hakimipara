//! The instance selects one CLI protocol. Workers and tool grants never cross keys.
mod backend;
mod codex;
pub(super) mod dsh;
use super::{Event, Handle, Options, Result};
use crate::mcp::Bridge;
pub(crate) use backend::Backend;
use hakimi_continuous::HostEffect;
use nix::{
    sys::signal::{killpg, Signal},
    unistd::Pid,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{sync_channel, SyncSender},
    time::{Duration, Instant},
};

fn usage(v: &Value) -> Value {
    let mut out = json!({});
    for k in [
        "input_tokens",
        "uncached_input_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
        "output_tokens",
        "thinking_tokens",
        "total_tokens",
        "promptTokenCount",
    ] {
        if let Some(n) = v[k].as_u64() {
            out[k] = n.into();
        }
    }
    if out.as_object().unwrap().is_empty() {
        Value::Null
    } else {
        out
    }
}

fn conversation(v: &Value) -> Option<String> {
    [v, &v["init"], &v["step_update"], &v["result"]]
        .iter()
        .find_map(|row| {
            row["conversation_id"]
                .as_str()
                .filter(|s| hakimi_continuous::valid_conversation_id(s))
                .map(str::to_owned)
        })
}

fn failure(raw: &str) -> &'static str {
    let text = raw.to_ascii_lowercase();
    if ["429", "resource_exhausted", "rate limit", "quota exceeded"]
        .iter()
        .any(|s| text.contains(s))
    {
        "rateLimited"
    } else if ["unauthenticated", "401", "403", "invalid api key"]
        .iter()
        .any(|s| text.contains(s))
    {
        "upstream"
    } else {
        "failed"
    }
}

// No thought text, tool arguments, tool output, paths or raw diagnostics
// cross this boundary. A tool step is never a receipt.
fn project(v: &Value) -> Option<Value> {
    match v["event"].as_str()? {
        "init" => Some(json!({"event":"init"})),
        "step_update" => {
            let s = &v["step_update"];
            let kind = s["step_type"].as_str()?;
            if !matches!(kind, "agent_response" | "tool") {
                return None;
            }
            let state = match s["state"].as_str()? {
                "ACTIVE" => "ACTIVE",
                "DONE" => "DONE",
                "ERROR" => "ERROR",
                _ => return None,
            };
            let mut row = json!({"step_type":kind,"state":state,"step_index":s["step_index"].as_u64().unwrap_or(0)});
            if kind == "tool" {
                row["tool_name"] = "tool".into();
            } else {
                if let Some(t) = s["text_delta"].as_str() {
                    row["text_delta"] = t.into();
                }
                if state == "DONE" {
                    row["usage"] = usage(&s["usage"]);
                }
            }
            Some(json!({"event":"step_update","step_update":row}))
        }
        "result" => {
            let r = &v["result"];
            if !r.is_object() {
                return None;
            }
            if r["status"]
                .as_str()
                .is_some_and(|s| !s.eq_ignore_ascii_case("SUCCESS"))
            {
                return Some(json!({"failure":failure(r["error"].as_str().unwrap_or_default())}));
            }
            Some(
                json!({"event":"result","result":{"status":"SUCCESS","response":r["response"].as_str().unwrap_or_default(),"usage":usage(&r["usage"])}}),
            )
        }
        _ => None,
    }
}

pub(super) enum Line {
    Record {
        payload: Option<Value>,
        conversation: Option<String>,
        thinking_chars: usize,
        reset_thinking: bool,
    },
    Closed,
    Failed(&'static str),
}

fn read(stdout: impl std::io::Read, handle: Handle, serial: u64, backend: Backend) {
    let mut decoder = dsh::Decoder::default();
    let mut reader = BufReader::new(stdout);
    let mut data = Vec::new();
    loop {
        data.clear();
        use std::io::Read;
        match (&mut reader).take(4_194_305).read_until(b'\n', &mut data) {
            Ok(0) => break,
            Ok(n) if n <= 4_194_304 => (),
            _ => {
                let _ = handle.emit(Event::Model(serial, Line::Failed("failed")));
                return;
            }
        }
        let Ok(v) = serde_json::from_slice::<Value>(&data) else {
            if backend == Backend::Dsh {
                handle.emit(Event::Model(serial, Line::Failed("failed")));
                return;
            }
            data.fill(0);
            continue;
        };
        if backend == Backend::Dsh {
            if let Some(line) = decoder.push(&v) {
                if !handle.emit(Event::Model(serial, line)) {
                    return;
                }
            }
            data.fill(0);
            continue;
        }
        // Guard every step_update, even types excluded from CLI replay.
        // Only the UTF-16 count and the reset signal cross the reader boundary.
        let (thinking_chars, reset_thinking) = if v["event"] == "step_update" {
            let step = &v["step_update"];
            let chars = step["thinking_delta"]
                .as_str()
                .map_or(0, |s| s.encode_utf16().count());
            let reset = step["text_delta"].as_str().is_some_and(|s| !s.is_empty())
                || step["step_type"] == "tool"
                    && step["state"].as_str().is_some_and(|state| {
                        ["ACTIVE", "DONE", "ERROR"]
                            .iter()
                            .any(|v| state.eq_ignore_ascii_case(v))
                    });
            (chars, reset)
        } else {
            (0, false)
        };
        let payload = project(&v);
        let conversation = conversation(&v);
        drop(v);
        data.fill(0);
        if payload.is_none() && thinking_chars == 0 && !reset_thinking {
            continue;
        }
        let line = Line::Record {
            payload,
            conversation,
            thinking_chars,
            reset_thinking,
        };
        if !handle.emit(Event::Model(serial, line)) {
            return;
        }
    }
    handle.emit(Event::Model(serial, Line::Closed));
}

struct Worker {
    process: Child,
    serial: u64,
    turn: Option<String>,
    deadline: Instant,
    wall: Instant,
    thinking_until: Option<Instant>,
    thinking_chars: usize,
    writer: Option<SyncSender<String>>,
    bridge: Option<Bridge>,
    previous: Value,
    final_result: Option<Value>,
    closed: bool,
    error: std::sync::Arc<std::sync::Mutex<&'static str>>,
}
impl Worker {
    fn reset_thinking(&mut self) {
        self.thinking_until = None;
        self.thinking_chars = 0;
    }
    fn next_deadline(&self) -> Instant {
        self.thinking_until
            .map_or(self.deadline, |d| self.deadline.min(d))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(b) = &self.bridge {
            b.clear();
        }
        self.writer.take();
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = killpg(Pid::from_raw(self.process.id() as i32), Signal::SIGKILL);
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

pub(super) struct Pool {
    backend: Backend,
    binary: PathBuf,
    persistent_home: bool,
    dir: PathBuf,
    workers: HashMap<String, Worker>,
    conversations: HashMap<String, String>,
    selections: HashMap<String, (String, Option<String>)>,
    homes: HashMap<String, PathBuf>,
    model: String,
    effort: Option<String>,
    stream: bool,
    mcp: bool,
    timeout: Duration,
    max_thinking: Duration,
    max_thinking_chars: usize,
    wall: Duration,
    idle: Duration,
    max_idle: usize,
    counter: u64,
    handle: Handle,
}
impl Pool {
    pub fn new(opt: &Options, cfg: &Value, dir: &Path, handle: Handle) -> Result<Self> {
        let backend = Backend::parse(cfg)?;
        let model = cfg["model"].as_str().unwrap_or(super::DEFAULT_MODEL);
        if model.is_empty()
            || model.starts_with('-')
            || model.len() > 128
            || !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.:/-".contains(&c))
        {
            return Err("invalid_model");
        }
        let mode = cfg["mode"].as_str().unwrap_or(backend.mode());
        if !matches!(mode, "stream" | "print") {
            return Err("invalid_model_mode");
        }
        let effort = cfg["effort"]
            .as_str()
            .filter(|e| {
                if backend != Backend::Agy {
                    return *e != "none";
                }
                matches!(*e, "low" | "medium" | "high" | "xhigh")
                    && !matches!(
                        model.rsplit('-').next(),
                        Some("low" | "medium" | "high" | "xhigh" | "max")
                    )
            })
            .map(str::to_owned);
        let timeout = Duration::from_millis(
            cfg["timeoutMs"]
                .as_u64()
                .or_else(|| cfg["turnTimeoutMs"].as_u64())
                .filter(|n| *n > 0)
                .unwrap_or(600000)
                .clamp(100, 900000),
        );
        let wall = if cfg.get("timeoutMs").is_some() {
            timeout
        } else {
            Duration::from_secs(2700)
        };
        Ok(Self {
            backend,
            binary: opt.binary.clone().ok_or("missing_model_binary")?,
            persistent_home: opt.managed && cfg["persistentHome"] == true,
            dir: dir.into(),
            workers: HashMap::new(),
            conversations: HashMap::new(),
            selections: HashMap::new(),
            homes: HashMap::new(),
            model: model.into(),
            effort,
            stream: mode == "stream",
            mcp: cfg["mcp"] != false,
            timeout,
            max_thinking: Duration::from_millis(
                cfg["maxThinkingMs"].as_u64().unwrap_or(75_000).min(300_000),
            ),
            max_thinking_chars: cfg["maxThinkingChars"]
                .as_u64()
                .unwrap_or(5_500)
                .min(50_000) as usize,
            wall,
            idle: Duration::from_millis(
                cfg["warmIdleTtlMs"]
                    .as_u64()
                    .filter(|v| *v != 0)
                    .unwrap_or(7200000)
                    .clamp(10000, 2_147_483_647),
            ),
            max_idle: cfg["maxWarmProcesses"]
                .as_f64()
                .filter(|n| *n != 0.)
                .unwrap_or(4.)
                .round()
                .clamp(1., 12.) as usize,
            counter: 0,
            handle,
        })
    }
    pub(super) fn restore(&mut self, host: &mut super::Host) -> Result<()> {
        if self.persistent_home {
            let source = self
                .binary
                .canonicalize()
                .map_err(|_| "invalid_model_binary")?;
            let profile = crate::standalone::active().map_err(|_| "invalid_profile")?;
            let mut scope = format!("{}:{}", profile, source.display());
            if self.backend != Backend::Agy {
                scope = format!("{}:{}:{}", self.backend.name(), self.mcp, scope);
            }
            self.conversations = host.restore_model_contexts(scope)?;
        }
        Ok(())
    }
    pub(super) fn remember(&self, host: &super::Host, key: &str) -> Result<()> {
        if self.persistent_home {
            if let Some(conv) = self.conversations.get(key) {
                host.remember_model_context(key, conv)?;
            }
        }
        Ok(())
    }
    pub(super) fn backend(&self) -> Backend {
        self.backend
    }
    pub(super) fn binary(&self) -> &Path {
        &self.binary
    }
    pub(super) fn set_stream(&mut self, stream: bool) {
        if stream != self.stream {
            self.workers.clear();
            self.stream = stream
        }
    }
    pub(super) fn home(&self, key: &str) -> Option<(PathBuf, PathBuf, Option<String>)> {
        // AGY local image lookup expects an AGY conversation and home.
        if self.backend != Backend::Agy {
            return None;
        }
        let work = self.homes.get(key)?.clone();
        let identity = if self.persistent_home {
            crate::standalone::credential_home(key).ok()?
        } else {
            work.clone()
        };
        Some((work, identity, self.conversations.get(key).cloned()))
    }
    pub fn connected(&self) -> bool {
        self.workers.values().any(|w| !w.closed)
    }
    pub fn info(&self) -> Value {
        json!({"backend":self.backend.name(),"mode":if self.stream{"stream"}else{"print"},"mcp":self.mcp,"model":self.model,"maxWarmProcesses":self.max_idle,"effort":self.effort})
    }
    fn spawn(&mut self, key: &str, id: &str, text: &str, permissions: &Value) -> Result<Worker> {
        self.counter += 1;
        let serial = self.counter;
        let home = self
            .homes
            .entry(key.to_owned())
            .or_insert_with(|| self.dir.join(format!("h{serial:x}")))
            .clone();
        let backend = self.backend;
        let identity = if self.persistent_home {
            let root = crate::standalone::credential_home(key).map_err(|_| "invalid_model_home")?;
            if backend == Backend::Agy {
                root
            } else {
                let path = root.join(backend.name());
                crate::standalone::private_dir(&path).map_err(|_| "invalid_model_home")?;
                path
            }
        } else {
            home.clone()
        };
        crate::standalone::private_dir(&home).map_err(|_| "workspace_failed")?;
        let workspace = if backend == Backend::Agy {
            &home
        } else {
            &identity
        }
        .join("cat-workspace");
        crate::standalone::private_dir(&workspace).map_err(|_| "workspace_failed")?;
        let bridge = if self.mcp {
            // The conversation home survives an idle eviction; the old RPC
            // endpoint never does. Each child gets its own socket directory.
            let endpoint = self.dir.join(format!("p{serial:x}"));
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&endpoint)
                .map_err(|_| "workspace_failed")?;
            let bridge = Bridge::start(&endpoint, self.handle.clone())?;
            bridge.bind(key, id, permissions);
            Some(bridge)
        } else {
            None
        };
        install_protocol(&workspace, bridge.as_ref(), backend, permissions)
            .map_err(|_| "workspace_failed")?;
        let mut cmd = Command::new(&self.binary);
        cmd.current_dir(&workspace)
            .env_clear()
            .process_group(0)
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "Asia/Shanghai")
            .env("LANG", "C.UTF-8")
            .env("HOME", &identity)
            .env("USERPROFILE", &identity)
            .env("TMPDIR", &home)
            .env("XDG_CONFIG_HOME", identity.join(".config"))
            .env("XDG_DATA_HOME", identity.join(".local/share"))
            .env("QQ_BRIDGE_SELF_KEY", key)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.persistent_home {
            super::local_proxy(&mut cmd);
        }
        let (model, effort) = &self.selections[key];
        let resume = self.conversations.get(key).map(String::as_str);
        let socket = bridge.as_ref().map(Bridge::path);
        match backend {
            Backend::Agy => {
                cmd.env("AGY_HOME", &identity)
                    .env("BOT_AGY_HOME", &identity);
                if self.persistent_home {
                    cmd.arg("--no-server");
                }
                if self.stream {
                    cmd.args(["--input-format", "stream-json"]);
                }
                cmd.args(["--output-format", "stream-json", "--model", model]);
                if let Some(effort) = effort {
                    cmd.args(["--effort", effort]);
                }
                if let Some(conv) = resume {
                    cmd.args(["--conversation", conv]);
                }
                if self.mcp && permissions["canAskAstra"] == true {
                    // Non-interactive AGY still checks MCP permissions after PreToolUse.
                    cmd.args([
                        "--settings",
                        r#"{"permissions":{"allow":["mcp(qq-cat-runtime_onebot/qq_ask_astra)"]}}"#,
                    ]);
                }
                cmd.arg("--disable-slash-commands");
                if !self.stream {
                    cmd.arg(format!("--print={text}"));
                }
            }
            Backend::Codex => codex::configure(&mut cmd, &identity, socket)?,
            Backend::Dsh => dsh::configure(
                &mut cmd,
                &identity,
                model,
                effort.as_deref(),
                resume,
                socket.map(|path| (path, permissions)),
            )?,
        }
        let mut child = cmd.spawn().map_err(|_| "model_spawn_failed")?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let error = std::sync::Arc::new(std::sync::Mutex::new("failed"));
        let mut worker = Worker {
            process: child,
            serial,
            turn: Some(id.into()),
            deadline: Instant::now() + self.timeout,
            wall: Instant::now() + self.wall,
            thinking_until: None,
            thinking_chars: 0,
            writer: None,
            bridge,
            previous: Value::Null,
            final_result: None,
            closed: false,
            error: error.clone(),
        };
        let handle = self.handle.clone();
        if backend == Backend::Codex {
            let (tx, rx) = sync_channel(1);
            worker.writer = Some(tx);
            let session = codex::Session {
                workspace,
                model: model.clone(),
                effort: effort.clone(),
                resume: resume.map(str::to_owned),
                prompts: rx,
            };
            std::thread::Builder::new()
                .spawn(move || {
                    if let Err(reason) = session.run(stdin, stdout, &handle, serial) {
                        handle.emit(Event::Model(serial, Line::Failed(reason)));
                    }
                })
                .map_err(|_| "model_reader_failed")?;
        } else {
            std::thread::Builder::new()
                .spawn(move || read(stdout, handle, serial, backend))
                .map_err(|_| "model_reader_failed")?;
            if self.stream || backend == Backend::Dsh {
                let (tx, rx) = sync_channel::<String>(1);
                worker.writer = Some(tx);
                let handle = self.handle.clone();
                std::thread::Builder::new()
                    .spawn(move || {
                        while let Ok(line) = rx.recv() {
                            if writeln!(stdin, "{line}")
                                .and_then(|_| stdin.flush())
                                .is_err()
                            {
                                handle.emit(Event::Model(serial, Line::Failed("failed")));
                                break;
                            }
                            if backend == Backend::Dsh {
                                break;
                            }
                        }
                    })
                    .map_err(|_| "model_writer_failed")?;
            }
        }
        std::thread::Builder::new()
            .spawn(move || {
                use std::io::Read;
                let mut stream = stderr;
                let mut bytes = [0; 4096];
                while let Ok(n) = stream.read(&mut bytes) {
                    if n == 0 {
                        break;
                    }
                    let reason = failure(&String::from_utf8_lossy(&bytes[..n]));
                    if reason != "failed" {
                        *error.lock().unwrap() = reason;
                    }
                }
            })
            .map_err(|_| "model_reader_failed")?;
        Ok(worker)
    }
    pub fn start(&mut self, e: &HostEffect, permissions: &Value) -> Result<()> {
        let key = e.value["key"].as_str().ok_or("invalid_scope")?;
        let id = e.value["turnId"].as_str().ok_or("invalid_turn")?;
        let name = e.value["model"].as_str().unwrap_or(&self.model);
        let level = if matches!(
            name.rsplit('-').next(),
            Some("low" | "medium" | "high" | "xhigh" | "max")
        ) {
            None
        } else {
            e.value["effort"]
                .as_str()
                .or(self.effort.as_deref())
                .filter(|s| *s != "none")
                .map(str::to_owned)
        };
        let selection = if self.backend == Backend::Agy {
            (name.to_owned(), level)
        } else {
            (self.model.clone(), self.effort.clone())
        };
        if e.reset
            || self
                .selections
                .get(key)
                .is_some_and(|old| old != &selection)
        {
            self.forget(key);
        }
        self.selections.insert(key.into(), selection);
        let text = e.prompt(self.backend == Backend::Agy && self.stream);
        if self.workers.get_mut(key).is_some_and(|w| {
            w.turn.is_some() || w.closed || !matches!(w.process.try_wait(), Ok(None))
        }) {
            self.workers.remove(key);
        }
        if !self.workers.contains_key(key) {
            if self.workers.len() >= self.max_idle {
                if let Some(old) = self
                    .workers
                    .iter()
                    .filter(|(_, w)| w.turn.is_none())
                    .min_by_key(|(_, w)| w.deadline)
                    .map(|(k, _)| k.clone())
                {
                    self.workers.remove(&old);
                }
            }
            let worker = self.spawn(key, id, &text, permissions)?;
            self.workers.insert(key.into(), worker);
        }
        let w = self.workers.get_mut(key).unwrap();
        if let Some(b) = &w.bridge {
            b.bind(key, id, permissions);
        }
        w.reset_thinking();
        w.turn = Some(id.into());
        w.deadline = Instant::now() + self.timeout;
        w.wall = Instant::now() + self.wall;
        *w.error.lock().unwrap() = "failed";
        if let Some(tx) = &w.writer {
            let payload = if self.backend == Backend::Agy {
                format!(r#"{{"event":"user","message":{{"content":{}}}}}"#, text)
            } else {
                text
            };
            tx.try_send(payload).map_err(|_| "model_write_failed")?;
        }
        Ok(())
    }
    pub fn forget(&mut self, key: &str) {
        self.workers.remove(key);
        self.conversations.remove(key);
        self.homes.remove(key);
        self.selections.remove(key);
    }
    pub fn refresh(&mut self, host: &super::Host) {
        for (key, w) in &self.workers {
            if let (Some(id), Some(bridge)) = (&w.turn, &w.bridge) {
                if host.bound_key(id) == Some(key.as_str()) {
                    bridge.bind(key, id, &host.model_permissions(key));
                } else {
                    bridge.clear();
                }
            }
        }
    }
    pub fn cancel(&mut self, id: &str) {
        self.workers.retain(|_, w| w.turn.as_deref() != Some(id));
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.workers
            .values()
            .map(|w| {
                if w.closed {
                    w.next_deadline()
                        .min(Instant::now() + Duration::from_millis(10))
                } else {
                    w.next_deadline()
                }
            })
            .min()
    }
    pub fn expire(&mut self) -> Vec<Value> {
        // An EOF on stdout alone is not a successful exit. Check only those
        // children that already closed their pipe, keeping all other keys live.
        let closing: Vec<_> = self
            .workers
            .values()
            .filter(|w| w.closed)
            .map(|w| w.serial)
            .collect();
        let mut out: Vec<_> = closing
            .into_iter()
            .filter_map(|serial| self.event(serial, Line::Closed))
            .collect();
        let now = Instant::now();
        self.workers.retain(|_, w| {
            if w.next_deadline() > now {
                return true;
            }
            if let Some(id) = &w.turn {
                out.push(json!({"op":"fail","kind":"failed","turnId":id}));
            }
            false
        });
        out
    }
    pub fn event(&mut self, serial: u64, line: Line) -> Option<Value> {
        let key = self
            .workers
            .iter()
            .find(|(_, w)| w.serial == serial)?
            .0
            .clone();
        let w = self.workers.get_mut(&key)?;
        if w.turn.is_none() {
            if matches!(line, Line::Closed | Line::Failed(_)) {
                self.workers.remove(&key);
            }
            return None;
        }
        let id = w.turn.clone()?;
        let model = self.selections.get(&key)?.0.clone();
        let mut done = false;
        let now = Instant::now();
        // A queued result or reset cannot revive an already expired step.
        if now >= w.next_deadline() {
            self.workers.remove(&key);
            return Some(json!({"op":"fail","turnId":id,"kind":"failed"}));
        }
        let event = match line {
            Line::Record {
                payload,
                conversation,
                thinking_chars,
                reset_thinking,
            } => {
                w.deadline = (now + self.timeout).min(w.wall);
                if thinking_chars > 0 {
                    if w.thinking_chars == 0 && !self.max_thinking.is_zero() {
                        w.thinking_until = Some(now + self.max_thinking);
                    }
                    w.thinking_chars = w.thinking_chars.saturating_add(thinking_chars);
                    // The old client checks the limit before handling text or a
                    // tool transition from the very same update.
                    if self.max_thinking_chars > 0 && w.thinking_chars >= self.max_thinking_chars {
                        self.workers.remove(&key);
                        return Some(json!({"op":"fail","turnId":id,"kind":"failed"}));
                    }
                }
                if reset_thinking {
                    w.reset_thinking()
                }
                let mut record = payload?;
                if let Some(conv) = conversation {
                    if self.backend == Backend::Dsh
                        && self.conversations.get(&key).is_some_and(|id| id != &conv)
                    {
                        self.workers.remove(&key);
                        return Some(json!({"op":"fail","turnId":id,"kind":"failed"}));
                    }
                    self.conversations.insert(key.clone(), conv);
                }
                if let Some(kind) = record["failure"].as_str() {
                    let failure = json!({"op":"fail","turnId":id,"kind":kind});
                    self.workers.remove(&key);
                    return Some(failure);
                }
                if record["event"] == "result" {
                    if !self.stream {
                        w.final_result = Some(record);
                        return None;
                    }
                    done = true;
                    let usage = &mut record["result"]["usage"];
                    if self.backend == Backend::Agy && usage.is_object() {
                        let current = hakimi_continuous::normalize_cli_usage(
                            usage,
                            &Value::from(model.as_str()),
                        );
                        let mut delta = json!({});
                        for (dest, src) in [
                            ("input_tokens", "input_tokens"),
                            ("uncached_input_tokens", "inputTokens"),
                            ("output_tokens", "outputTokens"),
                            ("thinking_tokens", "reasoningTokens"),
                            ("cache_read_tokens", "cacheReadTokens"),
                            ("cache_write_tokens", "cacheWriteTokens"),
                            ("total_tokens", "total_tokens"),
                        ] {
                            delta[dest] = (current[src].as_f64().unwrap_or(0.)
                                - w.previous[src].as_f64().unwrap_or(0.))
                            .max(0.)
                            .into();
                        }
                        w.previous = current;
                        *usage = delta;
                    }
                }
                record
            }
            Line::Closed => {
                w.closed = true;
                let success = match w.process.try_wait() {
                    Ok(None) => return None,
                    Ok(Some(status)) => status.success(),
                    Err(_) => false,
                };
                if let Some(result) = w.final_result.take().filter(|_| success) {
                    done = true;
                    result
                } else {
                    let kind = *w.error.lock().unwrap();
                    self.workers.remove(&key);
                    return Some(json!({"op":"fail","turnId":id,"kind":kind}));
                }
            }
            Line::Failed(kind) => {
                self.workers.remove(&key);
                return Some(json!({"op":"fail","turnId":id,"kind":kind}));
            }
        };
        if done {
            if let Some(b) = &w.bridge {
                b.clear();
            }
            w.turn = None;
            w.reset_thinking();
            w.deadline = Instant::now() + self.idle;
            if !self.stream {
                self.workers.remove(&key);
            }
        }
        Some(
            json!({"op":if done{"complete"}else{"cliStream"},"turnId":id,"turn":{"model":model,"cliEvents":[event]}}),
        )
    }
}

// Only compile in the fork's own operating rules and static manifest. The
// launch command and socket come from the current executable and private
// runtime directory. There is no user-controlled hook or fallback to Node.
fn install_protocol(
    workspace: &Path,
    bridge: Option<&Bridge>,
    backend: Backend,
    permissions: &Value,
) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let write = |path: PathBuf, data: &str| -> std::io::Result<()> {
        if path.try_exists()? {
            fs::remove_file(&path)?;
        }
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?
            .write_all(data.as_bytes())
    };
    if workspace.canonicalize()? != workspace {
        return Err(std::io::Error::other("invalid_workspace"));
    }
    let mut rules = include_str!("../../../../cat-workspace/AGENTS.md")
        .replace("工具带当前 key、token，", "工具由宿主绑定当前会话，");
    if backend == Backend::Agy && bridge.is_some() {
        crate::imagegen::refs::append_rules(&mut rules, permissions);
        if permissions["canAskAstra"] == true {
            rules.push_str("\n被要求找 Astra、请救兵或确实需要第二意见时，直接调用 qq_ask_astra，参数 question 只写问题与必要背景。追问沿用本会话。每轮最多一次。建议只作参考，自己接话，别转发整段聊天、账号或内部信息。未成功别假装得到答复。\n");
        }
    }
    write(workspace.join("AGENTS.md"), &rules)?;
    if backend != Backend::Agy {
        return Ok(());
    }
    let mut plugin = workspace.to_owned();
    for name in [".agents", "plugins", "qq-cat-runtime"] {
        plugin.push(name);
        if !plugin.try_exists()? {
            fs::DirBuilder::new().mode(0o700).create(&plugin)?;
        }
        if plugin.canonicalize()? != plugin {
            return Err(std::io::Error::other("invalid_workspace"));
        }
    }
    write(
        plugin.join("plugin.json"),
        include_str!("../../../../cat-workspace/.agents/plugins/qq-cat-runtime/plugin.json"),
    )?;
    let exe = std::env::current_exe()?;
    let path = bridge.map_or(Path::new("-"), Bridge::path);
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace(char::from(39), "'\\''"));
    let guard = format!("{} --guard {}", quote(&exe), quote(path));
    let hooks = json!({"qq-cat-safety-guard":{"enabled":true,"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":guard,"timeout":10}]}]}});
    write(plugin.join("hooks.json"), &hooks.to_string())?;
    let servers = if bridge.is_some() {
        json!({"onebot":{"command":exe,"args":["--mcp",path]}})
    } else {
        json!({})
    };
    write(
        plugin.join("mcp_config.json"),
        &json!({"mcpServers":servers}).to_string(),
    )
}
