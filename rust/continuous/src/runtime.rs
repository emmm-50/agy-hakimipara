//! Explicit local transports, one serialized owner of all application state.
mod catalog;
mod management;
mod model;
pub(crate) use model::Backend;
mod overview;
mod resolve;
mod services;
use crate::{
    http_console::{random_hex, Console},
    mcp::Admin,
    platform::Platform,
};
use hakimi_continuous::{Host, HostOutput};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, BufRead, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, &'static str>;
type Response = SyncSender<Result<String>>;
pub(crate) fn validate_backend(cfg: &Value) -> Result<&'static str> {
    Ok(model::Backend::parse(cfg)?.name())
}
pub(crate) const DEFAULT_MODEL: &str = "gemini-4-hydrogen-low";
// Only local proxy endpoints set by the operator's service. Never forward
// credentials, proxy URLs with userinfo, shell variables or a home directory.
pub(crate) fn local_proxy(cmd: &mut std::process::Command) {
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
        if let Ok(s) = std::env::var(key) {
            if s.strip_prefix("http://127.0.0.1:")
                .and_then(|p| p.parse::<u16>().ok())
                .is_some_and(|p| p >= 1024 && p != 3120)
            {
                cmd.env(key, s);
            }
        }
    }
    cmd.env("NO_PROXY", "localhost,127.0.0.1,::1")
        .env("no_proxy", "localhost,127.0.0.1,::1");
}
pub(crate) fn root() -> PathBuf {
    hakimi_continuous::data_root().join("r")
}
#[derive(Default)]
pub struct Options {
    pub managed: bool,
    pub binary: Option<PathBuf>,
    pub auth: Option<PathBuf>,
}
impl Options {
    pub fn empty(&self) -> bool {
        !self.managed && self.binary.is_none() && self.auth.is_none()
    }
    fn validate(&self) -> Result<()> {
        if let Some(bin) = &self.binary {
            if !bin.is_absolute() || !bin.is_file() {
                return Err("invalid_model_binary");
            }
        }
        Ok(())
    }
}
fn local_file(path: &Path) -> bool {
    path.starts_with(root().parent().unwrap().join("tmp"))
        && path.canonicalize().ok().as_deref() == Some(path)
        && path.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1)
}
struct Workspace(PathBuf);
impl Workspace {
    fn create() -> Result<Self> {
        let base = root();
        if base.parent().unwrap().canonicalize().ok().as_deref() != base.parent() {
            return Err("invalid_runtime_root");
        }
        let mut d = fs::DirBuilder::new();
        d.mode(0o700);
        if !base.exists() {
            d.create(&base).map_err(|_| "runtime_directory_failed")?;
        }
        if base.canonicalize().ok().as_ref() != Some(&base) {
            return Err("invalid_runtime_root");
        }
        let dir = base.join(random_hex::<5>()?);
        d.create(&dir).map_err(|_| "runtime_directory_failed")?;
        Ok(Self(dir))
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
enum Event {
    Input(Value),
    Internal(Value),
    Eof,
    Invalid,
    Gateway(u64, Value),
    Platform(Value),
    Rpc(Value, Response),
    Service(u64, Value),
    Catalog(
        crate::standalone::engines::Source,
        Result<catalog::Listing>,
        Value,
        Response,
    ),
    Model(u64, model::Line),
}
#[derive(Clone)]
pub(crate) struct Handle(SyncSender<Event>);
impl Handle {
    fn emit(&self, event: Event) -> bool {
        self.0.send(event).is_ok()
    }
    pub(crate) fn request(&self, input: Value) -> Result<String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .try_send(Event::Rpc(input, tx))
            .map_err(|_| "runtime_busy")?;
        rx.recv_timeout(Duration::from_secs(915))
            .map_err(|_| "runtime_closed")?
    }
}
fn output(raw: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{raw}")
        .and_then(|_| out.flush())
        .map_err(|_| "output_closed")
}
struct Query {
    until: Instant,
    request: Value,
    plan: Value,
    tx: Response,
}
struct Runtime<'a> {
    host: Host,
    management_pending: HashMap<String, Response>,
    handle: Handle,
    managed: bool,
    engines: crate::standalone::engines::Menu,
    catalog_busy: bool,
    synthetic: bool,
    gateway_cfg: Value,
    gateway_live: Value,
    gateway_epoch: u64,
    services: services::Services,
    db: Option<&'a Connection>,
    config: Value,
    pending: HashMap<String, Response>,
    queries: HashMap<u64, Query>,
    query_id: u64,
    pool: Option<model::Pool>,
    platform: Option<Platform>,
    console: Option<Console>,
    _admin: Option<Admin>,
    _dir: Workspace,
    queue: VecDeque<Event>,
}
impl<'a> Runtime<'a> {
    fn open(
        mut host: Host,
        db: Option<&'a Connection>,
        mut init: Value,
        opts: Options,
        handle: Handle,
        now: i64,
    ) -> Result<Self> {
        opts.validate()?;
        let synthetic = init["runtime"]["synthetic"] == true;
        let explicit_profile = opts.managed
            && init["runtime"]["synthetic"] == false
            && init["config"]["policy"]["selfUserId"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|id| id > 0);
        if init["op"] != "init" || init.get("now").is_some() || !(synthetic || explicit_profile) {
            return Err("synthetic_init_required");
        }
        let mut cfg = init.as_object_mut().unwrap().remove("runtime").unwrap();
        if cfg.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "synthetic" | "model" | "onebot" | "console" | "adminMcp" | "services"
            )
        }) {
            return Err("invalid_runtime_options");
        }
        for (field, allowed) in [
            (
                "model",
                &[
                    "backend",
                    "mode",
                    "model",
                    "effort",
                    "timeoutMs",
                    "turnTimeoutMs",
                    "warmIdleTtlMs",
                    "maxThinkingMs",
                    "maxThinkingChars",
                    "persistentHome",
                    "maxWarmProcesses",
                    "mcp",
                ][..],
            ),
            ("console", &["host", "port"][..]),
        ] {
            if cfg.get(field).is_some_and(|v| {
                v.as_object()
                    .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
            }) {
                return Err("invalid_runtime_options");
            }
        }
        if cfg["onebot"].get("_auth").is_some() {
            return Err("invalid_platform_auth");
        }
        if let Some(path) = &opts.auth {
            if !cfg["onebot"].is_object()
                || !local_file(path)
                || !path
                    .metadata()
                    .is_ok_and(|m| m.mode() & 0o777 == 0o600 && m.len() <= 257)
            {
                return Err("invalid_platform_auth");
            }
            let value = fs::read_to_string(path).map_err(|_| "invalid_platform_auth")?;
            cfg["onebot"]["_auth"] = value.trim_end_matches('\n').into();
        }
        init["now"] = now.into();
        if cfg["model"].is_object() {
            model::Backend::parse(&cfg["model"])?.apply(&mut init["config"], &cfg["model"])?;
        }
        let engines = if opts.managed {
            crate::standalone::engines::Menu::load().map_err(|_| "invalid_profile")?
        } else {
            crate::standalone::engines::Menu::read_only(&cfg["model"])
        };
        if opts.managed && init["config"]["fixedBackendModel"] != true {
            init["config"]["agyCatalog"] = engines.agy().clone();
        }
        let services = services::Services::open(cfg["services"].take(), handle.clone())?;
        services.restrict(&mut init["config"]);
        let config = init["config"].clone();
        host.dispatch(init, db)?;
        let dir = Workspace::create()?;
        let mut pool = if cfg["model"].is_object() {
            Some(model::Pool::new(
                &opts,
                &cfg["model"],
                &dir.0,
                handle.clone(),
            )?)
        } else {
            None
        };
        if let Some(pool) = &mut pool {
            pool.restore(&mut host)?;
        }
        let admin = if cfg["adminMcp"] == true {
            Some(Admin::start(&dir.0, handle.clone())?)
        } else {
            None
        };
        let console = if cfg["console"].is_object() {
            let shared = cfg["console"]["port"]
                .as_u64()
                .filter(|port| {
                    explicit_profile
                        && (1024..=65535).contains(port)
                        && cfg["onebot"]["mode"] == "ws-reverse"
                        && cfg["onebot"]["reversePort"] == *port
                })
                .map(|p| p as u16);
            Some(Console::start(&cfg["console"], handle.clone(), shared)?)
        } else {
            None
        };
        let callback = handle.clone();
        let platform = if cfg["onebot"].is_object() {
            Some(Platform::start(
                &cfg["onebot"],
                &config["policy"]["selfUserId"],
                opts.managed && !synthetic,
                console.as_ref().and_then(Console::relay),
                move |v| {
                    callback.emit(Event::Gateway(0, v));
                },
            )?)
        } else {
            None
        };
        output(&json!({"ok":true,"event":"runtime_ready","model":pool.as_ref().map(model::Pool::info),
            "console":console.as_ref().map(Console::info),"onebot":platform.as_ref().map(Platform::info),
            "adminMcp":admin.as_ref().map(|v|json!({"path":v.path()}))}).to_string())?;
        Ok(Self {
            host,
            handle,
            managed: opts.managed,
            engines,
            catalog_busy: false,
            synthetic,
            management_pending: HashMap::new(),
            gateway_cfg: cfg["onebot"].clone(),
            gateway_live: cfg["onebot"].clone(),
            gateway_epoch: 0,
            services,
            db,
            config,
            pending: HashMap::new(),
            queries: HashMap::new(),
            query_id: 0,
            pool,
            platform,
            console,
            _admin: admin,
            _dir: dir,
            queue: VecDeque::new(),
        })
    }
    fn finish_rpc(&mut self, id: &str, r: Result<String>) {
        if let Some(tx) = self.pending.remove(id) {
            let _ = tx.try_send(r);
        }
    }
    fn stop(&mut self, id: &str) {
        if let Some(tx) = self.management_pending.remove(id) {
            let _ = tx.try_send(Err("delivery_unknown"));
        }
        self.services.cancel(id);
        self.finish_rpc(id, Err("turn_cancelled"));
        if let Some(p) = &self.platform {
            p.cancel(id);
        }
        if let Some(m) = &mut self.pool {
            m.cancel(id);
        }
    }
    fn publish(&self, key: &str, kind: &str, now: i64, delta: Option<&str>) {
        if let Some(c) = &self.console {
            c.publish(key, kind, now, delta);
        }
    }
    fn effects(&mut self, out: &HostOutput, now: i64) {
        if let Some(pool) = &mut self.pool {
            for key in &out.retired {
                pool.forget(key)
            }
        }
        for e in &out.effects {
            let id = e.value["turnId"].as_str().unwrap_or_default();
            let key = e.value["key"].as_str().unwrap_or_default();
            match e.value["type"].as_str() {
                Some("model") => self.publish(key, "turn_start", now, None),
                Some("cancelled") => self.publish(key, "turn_aborted", now, None),
                Some("toolResult") => self.publish(key, "tool_result", now, None),
                Some("send" | "toolSend") => {
                    for text in e.value["plan"]["messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        self.publish(key, "text_delta", now, Some(text));
                    }
                }
                _ => (),
            }
            match e.value["type"].as_str() {
                Some("cancelled") => self.stop(id),
                Some("toolResult") => {
                    let body = hakimi_continuous::encode_effect_result(e);
                    self.finish_rpc(id, Ok(body));
                }
                Some("model") => {
                    if let Some(m) = &mut self.pool {
                        if let Err(error) = m.start(e, &self.host.model_permissions(key)) {
                            m.cancel(id);
                            let kind = match error {
                                "missing_dsh_key"
                                | "invalid_dsh_key"
                                | "unexpected_codex_config" => "upstream",
                                _ => "failed",
                            };
                            self.queue.push_back(Event::Internal(
                                json!({"op":"fail","kind":kind,"turnId":id}),
                            ));
                        }
                    }
                }
                Some("send" | "toolSend") => {
                    if let Some(p) = &self.platform {
                        if !matches!(p.effect(&e.value), Ok(true)) {
                            let mut fail = json!({"op":"confirm","turnId":id,"sent":false});
                            if e.value["type"] == "toolSend" {
                                fail["op"] = "confirmSend".into();
                                fail["sendId"] = e.value["plan"]["sendId"].clone();
                            }
                            self.queue.push_back(Event::Platform(fail));
                        }
                    }
                }
                _ => (),
            }
        }
    }
    fn event(&mut self, event: Event, now: i64) -> Result<()> {
        if let Event::Gateway(epoch, value) = event {
            if epoch != self.gateway_epoch {
                return Ok(());
            }
            return self.event(Event::Platform(value), now);
        }
        let mut resolved = None;
        let (mut req, mut rpc, external) = match event {
            Event::Platform(mut v) if v["op"] == "platformQuery" => {
                let Some(q) = v["id"].as_u64().and_then(|id| self.queries.remove(&id)) else {
                    return Ok(());
                };
                resolved = Some((q.plan, v["result"].take()));
                (q.request, Some(q.tx), false)
            }
            Event::Catalog(src, result, req, tx) => {
                return self.catalog_done(src, result, req, tx, now)
            }
            Event::Service(id, data) => return self.service_done(id, data, now),
            Event::Input(_) if self.managed => return Err("managed_input_disabled"),
            Event::Input(v) => (v, None, true),
            Event::Rpc(v, tx) => (v, Some(tx), false),
            Event::Platform(v) | Event::Internal(v) => (v, None, false),
            Event::Model(serial, line) => {
                let Some(v) = self.pool.as_mut().and_then(|p| p.event(serial, line)) else {
                    return Ok(());
                };
                (v, None, false)
            }
            Event::Gateway(..) => unreachable!(),
            Event::Invalid => return output(r#"{"ok":false,"error":"invalid_json"}"#),
            Event::Eof => return Ok(()),
        };
        let id = req["turnId"].as_str().unwrap_or_default().to_owned();
        let op = req["op"].as_str().unwrap_or_default().to_owned();
        if op == "configure" {
            self.services.restrict(&mut req["config"]);
            if let Some(pool) = &self.pool {
                if let Err(error) = pool.backend().apply(&mut req["config"], &pool.info()) {
                    return output(&json!({"ok":false,"error":error}).to_string());
                }
            }
        }
        let configure = (op == "configure").then(|| req["config"].clone());
        let policy_change = op == "console"
            && req["request"]["method"] == "POST"
            && matches!(
                req["request"]["path"].as_str(),
                Some(
                    "/api/whitelist"
                        | "/api/permissions"
                        | "/api/role-mode"
                        | "/api/socialV2/activity"
                        | "/api/socialV2/custom-preset"
                        | "/api/memory-v2/affection/config"
                        | "/api/socialV2/config"
                )
            );
        // A configured transport owns its result channel. Only an unbound
        // adapter can be driven manually by the trusted JSONL harness.
        if external
            && ((self.platform.is_some() && matches!(op.as_str(), "confirm" | "confirmSend"))
                || (self.pool.is_some()
                    && matches!(op.as_str(), "cliStream" | "complete" | "toolCall" | "fail")))
        {
            return output(r#"{"ok":false,"error":"transport_owned"}"#);
        }
        if req.get("now").is_some()
            || !req.is_object()
            || external && req.get("deliveryUnknown").is_some()
        {
            return output(r#"{"ok":false,"error":"invalid_runtime_request"}"#);
        }
        if rpc.is_some() && op == "toolCall" && self.pending.contains_key(&id) {
            let _ = rpc.unwrap().try_send(Err("tool_pending"));
            return Ok(());
        }
        if op == "toolCall" && self.services.busy(&id) {
            if let Some(tx) = rpc {
                let _ = tx.try_send(Err("tool_pending"));
                return Ok(());
            }
            return output(r#"{"ok":false,"error":"tool_pending"}"#);
        }
        if op == "console"
            && req["request"]["path"] == "/api/restart"
            && req["request"]["method"] == "POST"
        {
            let result =
                if !self.managed || !self.host.service_console("canManageRuntime", "", false) {
                    Err("console_denied")
                } else if self.host.active() || self.services.working() {
                    Err("session_busy")
                } else {
                    crate::standalone::restart();
                    Ok(
                        json!({"ok":true,"message":"已请求重启本副本，请重新获取控制台入口。"})
                            .to_string(),
                    )
                };
            if let Some(tx) = rpc {
                let _ = tx.try_send(result);
                return Ok(());
            }
            return output(&result.unwrap_or_else(|e| json!({"ok":false,"error":e}).to_string()));
        }
        if op == "console"
            && req["request"]["method"] == "GET"
            && matches!(
                req["request"]["path"].as_str(),
                Some("/api/engine/model" | "/api/agy/config")
            )
            && req["request"]["query"].get("refresh").is_some()
        {
            let request = &req["request"];
            let query = &request["query"];
            let backend = match (request["path"].as_str(), query["refresh"].as_str()) {
                (Some("/api/engine/model"), Some("1" | "true"))
                    if self
                        .pool
                        .as_ref()
                        .is_some_and(|p| p.backend() == Backend::Agy) =>
                {
                    Some("agy")
                }
                (Some("/api/agy/config"), Some(b @ ("codex" | "dsh" | "agy"))) => Some(b),
                _ => None,
            };
            let Some(tx) = rpc.take() else {
                return output(r#"{"ok":false,"error":"invalid_catalog_request"}"#);
            };
            if let Some(name) = backend.filter(|_| {
                query.as_object().is_some_and(|v| v.len() == 1) && request["body"] == json!({})
            }) {
                self.refresh_catalog(name, req.clone(), tx);
            } else {
                let _ = tx.try_send(Err("invalid_catalog_request"));
            }
            return Ok(());
        }
        if let Some(result) = self.manage(&req, &mut rpc, now) {
            return result;
        }
        if services::handles(&req) {
            return self.service_request(req, rpc, now);
        }
        let voice = if !external && matches!(op.as_str(), "confirmSend" | "confirm") {
            let mut info = req
                .as_object_mut()
                .unwrap()
                .remove("_voice")
                .unwrap_or_else(|| json!({}));
            info["messageId"] = req["sentMessageIds"][0].clone();
            info
        } else {
            Value::Null
        };
        let key = self.host.bound_key(&id).map(str::to_owned);
        let check = rpc.is_some()
            && self.platform.is_some()
            && (req["request"]["path"] == "/api/onebot/contacts"
                || matches!(
                    req["tool"]["name"].as_str(),
                    Some("qq_get_message_detail" | "qq_get_message_images" | "qq_get_forward_msg")
                ));
        let original = check.then(|| req.clone());
        req["now"] = now.into();
        if op == "toolCall" && resolved.is_some() {
            let (plan, reply) = resolved.unwrap();
            let current = self.host.recheck_media(&req, now).unwrap_or_default();
            let result = resolve::finish(&plan, &current, &reply, &[]);
            if let Some(tx) = rpc {
                let _ = tx.try_send(Ok(result.to_string()));
            }
            if let Some(key) = key {
                self.publish(&key, "tool_result", now, None);
            }
            return Ok(());
        }
        let voice_settings = req["op"] == "console"
            && req["request"]["path"] == "/api/socialV2/config"
            && req["request"]["method"] == "GET"
            && self.host.service_console("canManageVoice", "", false);
        let inline = self
            .platform
            .as_ref()
            .and_then(|p| p.stage_inline(&mut req));
        let view = (op == "console"
            && req["request"]["method"] == "GET"
            && req["request"]["path"]
                .as_str()
                .is_some_and(overview::handles))
        .then(|| {
            let original = req.clone();
            req["request"]["path"] = "/api/status".into();
            original
        });
        let mut out = match self.host.dispatch(req, self.db) {
            Ok(out) => out,
            Err(error) => {
                if !external && matches!(op.as_str(), "confirmSend" | "confirm") {
                    if let Some(tx) = self.management_pending.remove(&id) {
                        let _ = tx.try_send(Err("delivery_unknown"));
                    }
                    self.services.cancel(&id)
                }
                if let Some(tx) = rpc {
                    let _ = tx.try_send(Err(error));
                    return Ok(());
                }
                if !external && matches!(op.as_str(), "complete" | "cliStream") {
                    self.queue
                        .push_back(Event::Internal(json!({"op":"cancel","turnId":id})));
                }
                return output(&json!({"ok":false,"error":error}).to_string());
            }
        };
        if matches!(op.as_str(), "complete" | "confirm") && !external {
            if let (Some(key), Some(pool)) = (key.as_deref(), self.pool.as_ref()) {
                if serde_json::from_str::<Value>(&out.result)
                    .is_ok_and(|v| v["status"] == "finished")
                {
                    pool.remember(&self.host, key)?;
                }
            }
        }
        if voice_settings {
            self.services.project_voice(&mut out.result);
        }
        if let Some(p) = &self.platform {
            p.commit_inline(inline, &out.result);
        }
        if let (Some(request), Some(mut status)) = (view, out.console_status.take()) {
            let config = json!({"synthetic":self.synthetic,"agentPreset":self.config["agentPreset"],"permissions":self.config["permissions"],"policy":self.config["policy"],"__overviewKeys":self.host.overview_keys(&request)});
            if status["ok"] == true {
                match overview::project(
                    &request,
                    &config,
                    self.platform.as_ref(),
                    self.pool.as_ref(),
                    &mut status,
                ) {
                    Ok(true) => {
                        if request["request"]["path"] == "/api/onebot/config"
                            && status["ok"] == true
                        {
                            status["consolePort"] = self.console.as_ref().map(Console::port).into();
                        }
                        out.result = status.to_string();
                        if check {
                            out.tool_data = Some(status);
                        }
                    }
                    Ok(false) => {}
                    Err(code) => out.result = json!({"ok":false,"error":code}).to_string(),
                }
            }
        }
        if let Some(request) = original {
            let current = out.tool_data.take().unwrap_or(Value::Null);
            let keys = self.host.overview_keys(&request);
            if let Some((plan, reply)) = resolved {
                out.result = resolve::finish(&plan, &current, &reply, &keys).to_string();
            } else if let Some(mut plan) = resolve::plan(&request, &current, &keys) {
                let online = plan["kind"] == "images" && self.services.media_online();
                plan["online"] = online.into();
                self.query_id = self.query_id.wrapping_add(1);
                let id = self.query_id;
                if self.queries.len() >= 32
                    || self.platform.as_ref().unwrap().query(id, &plan).is_err()
                {
                    out.result = json!({"ok":false,"error":"platform_busy"}).to_string();
                } else {
                    if let Some(k) = key.as_deref() {
                        self.publish(k, "tool_call", now, None);
                    }
                    self.queries.insert(
                        id,
                        Query {
                            until: Instant::now()
                                + Duration::from_secs(if online { 150 } else { 6 }),
                            request,
                            plan,
                            tx: rpc.take().unwrap(),
                        },
                    );
                    self.effects(&out, now);
                    return Ok(());
                }
            }
        }
        if !external && matches!(op.as_str(), "confirmSend" | "confirm") {
            if let Some(tx) = self.management_pending.remove(&id) {
                let sent: Value = serde_json::from_str(&out.result).unwrap_or_default();
                let result = if sent["sent"] == true {
                    Ok(json!({"ok":true,"message_id":voice["messageId"]}).to_string())
                } else if sent["deliveryUnknown"] == true {
                    Err("delivery_unknown")
                } else {
                    Err("send_failed")
                };
                let _ = tx.try_send(result);
            }
            self.service_receipt(&id, &out.result, voice, now)?;
        }
        if self.services.working()
            && matches!(
                op.as_str(),
                "message" | "notice" | "complete" | "cancel" | "fail" | "console"
            )
        {
            self.services.recheck(&self.host, now);
        }
        if configure.is_some() || policy_change {
            self.services.revoke();
            if let Some(pool) = &mut self.pool {
                pool.refresh(&self.host);
            }
            if let Some(c) = &self.console {
                c.revoke();
            }
        }
        if let Some(cfg) = configure {
            self.config = cfg;
        }
        if let Some(key) = key {
            match op.as_str() {
                "toolCall" => {
                    self.publish(&key, "tool_call", now, None);
                    if !out.pending && !out.effects.iter().any(|e| e.value["type"] == "toolSend") {
                        self.publish(&key, "tool_result", now, None);
                    }
                }
                "confirmSend" => self.publish(&key, "tool_result", now, None),
                "cliStream" => self.publish(&key, "turn_progress", now, None),
                "fail" => self.publish(&key, "turn_error", now, None),
                "cancel" => self.publish(&key, "turn_aborted", now, None),
                "complete" | "confirm" if self.host.bound_key(&id).is_none() => {
                    self.publish(&key, "turn_end", now, None)
                }
                _ => (),
            }
        }
        if let Some(tx) = rpc {
            if op == "toolCall"
                && (out.pending || out.effects.iter().any(|e| e.value["type"] == "toolSend"))
            {
                self.pending.insert(id.clone(), tx);
            } else {
                let answer = out
                    .tool_data
                    .as_ref()
                    .filter(|v| v["image"]["data"].is_string())
                    .map_or_else(|| out.result.clone(), Value::to_string);
                let _ = tx.try_send(Ok(answer));
            }
        } else if external || op != "cliStream" || !out.effects.is_empty() {
            output(&out.render(now))?;
        }
        if op == "confirmSend" {
            self.finish_rpc(&id, Ok(out.result.clone()));
        }
        if matches!(op.as_str(), "cancel" | "fail") {
            self.stop(&id);
        }
        self.effects(&out, now);
        Ok(())
    }
}
pub(super) fn run(host: Host, db: Option<&Connection>, opts: Options) -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(32);
    let handle = Handle(tx);
    let reader = handle.clone();
    std::thread::spawn(move || {
        for line in io::stdin().lock().split(b'\n') {
            let Ok(line) = line else {
                break;
            };
            if !reader.emit(
                serde_json::from_slice(&line)
                    .map(Event::Input)
                    .unwrap_or(Event::Invalid),
            ) {
                return;
            }
        }
        reader.emit(Event::Eof);
    });
    let result = drive(host, db, opts, handle, rx);
    if let Err(e) = result {
        output(&json!({"ok":false,"error":e}).to_string()).map_err(io::Error::other)?;
    }
    Ok(())
}
fn drive(
    host: Host,
    db: Option<&Connection>,
    opts: Options,
    h: Handle,
    rx: Receiver<Event>,
) -> Result<()> {
    let start = Instant::now();
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "clock_failed")?
        .as_millis();
    let now = || (epoch + start.elapsed().as_millis()) as i64;
    let Ok(Event::Input(init)) = rx.recv() else {
        return Err("init_required");
    };
    let mut rt = Runtime::open(host, db, init, opts, h, now())?;
    let run = (|| {
        let mut eof = false;
        loop {
            if eof && !rt.services.working() {
                break;
            }
            let time = now();
            rt.queries.retain(|id, q| {
                if q.until <= Instant::now() {
                    if let Some(p) = &rt.platform {
                        p.cancel_query(*id)
                    }
                    let _ = q.tx.try_send(Err("platform_timeout"));
                    false
                } else {
                    true
                }
            });
            if let Some(pool) = &mut rt.pool {
                rt.queue
                    .extend(pool.expire().into_iter().map(Event::Internal));
            }
            if rt.host.next_due_at().is_some_and(|at| at <= time) {
                let out = rt.host.dispatch(json!({"op":"tick","now":time}), db)?;
                if !out.effects.is_empty() {
                    output(&out.render(time))?;
                }
                rt.effects(&out, time);
            }
            let event = if let Some(e) = rt.queue.pop_front() {
                e
            } else {
                let deadline = rt
                    .host
                    .next_due_at()
                    .map(|at| Duration::from_millis(at.saturating_sub(now()).max(0) as u64));
                let process = rt
                    .pool
                    .as_ref()
                    .and_then(model::Pool::deadline)
                    .map(|t| t.saturating_duration_since(Instant::now()));
                let query = rt
                    .queries
                    .values()
                    .map(|q| q.until.saturating_duration_since(Instant::now()))
                    .min();
                let wait = deadline.into_iter().chain(process).chain(query).min();
                match wait.map_or_else(
                    || rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    |d| rx.recv_timeout(d),
                ) {
                    Ok(Event::Eof) if rt.services.working() => {
                        if rt.pool.is_some() || rt.console.is_some() {
                            rt.services.revoke();
                        }
                        eof = true;
                        continue;
                    }
                    Ok(Event::Eof) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(e) => e,
                    Err(RecvTimeoutError::Timeout) => continue,
                }
            };
            rt.event(event, now())?;
        }
        Ok(())
    })();
    drop(rx);
    rt.pending.clear();
    run
}
