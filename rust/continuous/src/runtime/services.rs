//! Runtime-only adapters. Blocking providers run off the session owner.
//! Authority is checked at admission and again before publishing or sending.
use super::*;
use crate::{
    imagegen,
    platform::MediaReader,
    service_http,
    service_tools::{self, Spec},
    voice, web,
};
use std::{
    os::unix::fs::OpenOptionsExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};
type Answer = std::result::Result<Value, String>;
type Stop = Arc<AtomicBool>;
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn error(e: &str) -> Value {
    json!({"ok":false,"error":e})
}
fn reply(tx: Option<Response>, v: Value) -> Result<()> {
    if let Some(tx) = tx {
        let _ = tx.try_send(Ok(v.to_string()));
        Ok(())
    } else {
        output(&json!({"event":"service_result","ok":v["ok"]!=false && v.get("error").is_none(),"result":v}).to_string())
    }
}
pub(super) struct Services {
    root: PathBuf,
    cfg: Value,
    handle: Handle,
    jobs: HashMap<u64, Job>,
    receipts: HashMap<String, Delivery>,
    next: u64,
    turn_images: HashMap<String, usize>,
    astra_turns: HashMap<String, String>,
    quota: HashMap<(String, &'static str), Vec<i64>>,
}
struct Job {
    call: Call,
    tx: Option<Response>,
    cancel: Stop,
    thread: thread::JoinHandle<()>,
}
struct Delivery {
    fallback: Option<Call>,
    name: String,
    tx: Option<Response>,
    detail: Value,
    key: String,
    category: &'static str,
    quota_key: String,
}
#[derive(Clone)]
struct Call {
    spec: Option<&'static Spec>,
    turn: String,
    key: String,
    name: String,
    method: String,
    route: String,
    flag: &'static str,
    args: Value,
    plans: Vec<Value>,
}
impl Call {
    fn quota_key(&self) -> &str {
        if self.route == "manual" {
            "operator:cli"
        } else {
            &self.key
        }
    }
    fn category(&self) -> &'static str {
        match self.route.as_str() {
            "speak" | "sendVoice" | "manual" => "voice",
            "local" | "generate" | "webImage" | "sendSelfImage" => "image",
            _ => "",
        }
    }
    fn sends(&self) -> bool {
        self.spec.is_some_and(Spec::sends) || self.route == "manual" && self.args["dryRun"] != true
    }
    fn authorize(&self, host: &Host, now: i64) -> Result<()> {
        if let Some(spec) = self.spec {
            if host.service_grant(&self.turn, self.flag, now) != Some(self.key.as_str())
                || !spec.allowed(&host.model_permissions(&self.key))
            {
                return Err("tool_denied");
            }
        } else if !host.service_console(self.flag, &self.key, self.sends()) {
            return Err("console_denied");
        }
        Ok(())
    }
    fn references(&self, host: &Host, now: i64) -> Result<Vec<Value>> {
        let audio = matches!(self.route.as_str(), "audio" | "video");
        let ids = if audio {
            vec![self.args["messageId"].clone()]
        } else if self.route == "generate" {
            hakimi_continuous::image_request::prepare(&self.key, &self.args)?["referenceMessageIds"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        } else {
            return Ok(vec![]);
        };
        let name = if audio {
            self.name.as_str()
        } else {
            "qq_get_message_images"
        };
        ids.into_iter()
            .map(|id| {
                let tool = json!({"name":name,"arguments":{"messageId":id}});
                let req = json!({"op":"toolCall","turnId":self.turn,"tool":tool});
                let data = host.recheck_media(&req, now).ok_or("media_denied")?;
                resolve::plan(&req, &data, &[]).ok_or("media_not_visible")
            })
            .collect()
    }
    fn from_request(req: &Value, host: &Host) -> Result<Self> {
        let mut c = Self {
            spec: None,
            turn: String::new(),
            key: String::new(),
            name: String::new(),
            method: String::new(),
            route: String::new(),
            flag: "",
            args: json!({}),
            plans: vec![],
        };
        if req["op"] == "toolCall" {
            let spec = service_tools::find(s(&req["tool"]["name"])).ok_or("tool_denied")?;
            if req["tool"].as_object().is_none_or(|o| o.len() != 2) {
                return Err("invalid_tool_request");
            }
            c.turn = s(&req["turnId"]).into();
            c.key = host.bound_key(&c.turn).ok_or("invalid_turn")?.into();
            c.spec = Some(spec);
            c.flag = spec.flag;
            c.name = spec.name.into();
            c.args = req["tool"]["arguments"].clone();
            spec.validate(&c.args, &c.key)?;
            c.args["key"] = c.key.clone().into();
            c.route = spec.route.into();
        } else {
            let r = &req["request"];
            let path = s(&r["path"]);
            let method = s(&r["method"]);
            if !req["key"].is_null() || !matches!(method, "GET" | "POST") {
                return Err("invalid_console_request");
            }
            for raw in [&r["query"], &r["body"]] {
                if raw.is_null() {
                    continue;
                }
                for (k, v) in raw.as_object().ok_or("invalid_console_request")? {
                    if c.args.get(k).is_some()
                        || matches!(
                            k.as_str(),
                            "scope"
                                | "turnId"
                                | "policy"
                                | "token"
                                | "headers"
                                | "permissions"
                                | "online"
                        )
                    {
                        return Err("invalid_console_request");
                    }
                    c.args[k] = v.clone()
                }
            }
            c.name = path.into();
            c.method = method.into();
            let (flag, route) = match (method, path) {
                ("GET", "/api/voice/list" | "/api/socialV2/voices") => ("canManageVoice", "list"),
                ("POST", "/api/send/voice" | "/api/voice/send") => {
                    let target = c.args.get("target").unwrap_or(&c.args["key"]);
                    let parsed = hakimi_continuous::voice_text::parse_target_key(s(target))
                        .ok_or("invalid_voice_target")?;
                    c.key = s(&parsed["key"]).into();
                    if c.args.get("key").is_some_and(|v| v != &c.key) {
                        return Err("scope_mismatch");
                    }
                    c.args["key"] = c.key.clone().into();
                    ("canManageVoice", "manual")
                }
                ("POST", "/api/socialV2/config")
                    if c.args.as_object().is_some_and(|o| o.len() == 1)
                        && c.args["voice"]["tts"].is_object() =>
                {
                    c.args = c.args["voice"].take();
                    c.args["config"] = c.args["tts"].take();
                    ("canManageVoice", "tts")
                }
                (_, "/api/voice/tts/config") => ("canManageVoice", "tts"),
                ("POST", "/api/voice/tts/preview") => ("canManageVoice", "preview"),
                ("GET", "/api/self-image" | "/api/socialV2/self-image") => {
                    ("canManageImages", "getSelfImage")
                }
                ("POST", "/api/self-image") => ("canManageImages", "setSelfImage"),
                ("POST", "/api/self-image/delete") => ("canManageImages", "deleteSelfImage"),
                _ => return Err("unsupported_console_route"),
            };
            c.route = route.into();
            c.flag = flag
        }
        Ok(c)
    }
}
pub(super) fn handles(r: &Value) -> bool {
    match s(&r["op"]) {
        "toolCall" => service_tools::find(s(&r["tool"]["name"])).is_some(),
        "console" => {
            r["request"]["method"] == "POST"
                && r["request"]["path"] == "/api/socialV2/config"
                && r["request"]["body"].get("voice").is_some()
                || [
                    "/api/self-image",
                    "/api/socialV2/self-image",
                    "/api/voice/",
                    "/api/send/voice",
                    "/api/socialV2/voices",
                ]
                .iter()
                .any(|p| s(&r["request"]["path"]).starts_with(p))
        }
        _ => false,
    }
}
fn tts_config(root: &Path, cfg: &Value, patch: Option<&Value>) -> Answer {
    let path = root.join("tts.json");
    let mut value = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(f)
            if f.metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 65536 && m.nlink() == 1) =>
        {
            serde_json::from_reader(f).map_err(|_| "invalid_tts_settings")?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => cfg["tts"].clone(),
        _ => return Err("invalid_tts_settings".into()),
    };
    value = voice::normalize(&value, &Value::Null);
    if let Some(raw) = patch {
        if !raw.is_object() {
            return Err("invalid_tts_settings".into());
        }
        value = voice::normalize(raw, &value);
        let data = value.to_string();
        if data.len() >= 65536 {
            return Err("invalid_tts_settings".into());
        }
        let tmp = root.join(random_hex::<16>()?);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|_| "tts_save_failed")?;
        if f.write_all(data.as_bytes())
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(&tmp, path))
            .is_err()
        {
            let _ = fs::remove_file(tmp);
            return Err("tts_save_failed".into());
        }
    }
    Ok(value)
}
fn run(
    c: &Call,
    root: &Path,
    cfg: &Value,
    online: bool,
    reader: Option<MediaReader>,
    home: Option<(PathBuf, PathBuf, Option<String>)>,
    stop: Stop,
) -> Answer {
    let cancel = service_http::cancelled;
    if cancel() {
        return Err("cancelled".into());
    }
    let a = &c.args;
    let route = c.route.as_str();
    match route {
        "astra" if online => Ok(crate::standalone::astra::ask(
            root,
            &cfg["astra"],
            &c.key,
            s(&a["question"]),
        )?),
        "status" => {
            let probe = reader.ok_or("platform_unavailable")?.probe()?;
            Ok(
                json!({"ok":true,"user_id":probe["self"]["user_id"],"nickname":probe["self"]["nickname"],"online":probe["status"]["online"],"good":probe["status"]["good"]}),
            )
        }
        "tts" | "list" | "manual" | "preview" | "speak" | "sendVoice" => {
            let mut v = cfg["voice"].clone();
            if !v.is_object() {
                v = json!({})
            }
            v["online"] = (online && v["online"] == true).into();
            v["trustedTts"] = cfg["voice"]["tts"].clone();
            v["tts"] = tts_config(
                root,
                &v,
                (route == "tts" && c.method == "POST").then_some(a.get("config").unwrap_or(a)),
            )?;
            if route == "tts" {
                return Ok(voice::config(&v["tts"]));
            }
            if route == "list" {
                return voice::list(root, &v, a, c.spec.is_some(), &cancel);
            }
            match voice::prepare(root, &v, a, route, &cancel) {
                Err(e)
                    if e != "voice_sensitive_text"
                        && route == "speak"
                        && v["tts"]["enabled"] == true
                        && v["tts"]["fallbackToText"] == true
                        && !cancel() =>
                {
                    Ok(
                        json!({"fallbackText":true,"verified":false,"fallbackReason":"synthesis_failed"}),
                    )
                }
                Ok(mut result) if route == "speak" => {
                    result["_allowFallback"] = v["tts"]["fallbackToText"].clone();
                    Ok(result)
                }
                r => r,
            }
        }
        "video" => {
            Ok(reader
                .ok_or("platform_unavailable")?
                .video(root, &c.plans[0], &stop, online)?)
        }
        "audio" => Ok(reader.ok_or("platform_unavailable")?.audio(
            root,
            &c.plans[0],
            &stop,
            online && cfg["voice"]["online"] == true,
        )?),
        "local" => Ok(imagegen::local(
            &home.ok_or("isolated_model_home_required")?,
            a,
        )?),
        "generate" => {
            if !online || cfg["imagegen"]["enabled"] != true {
                return Err("imagegen_disabled".into());
            }
            let refs = if c.plans.is_empty() {
                vec![]
            } else {
                reader
                    .ok_or("platform_unavailable")?
                    .references(&c.plans, &stop)?
            };
            Ok(imagegen::generate(
                root,
                &cfg["imagegen"],
                a,
                &refs,
                &cancel,
            )?)
        }
        "getSelfImage" | "sendSelfImage" | "setSelfImage" | "deleteSelfImage" => {
            Ok(imagegen::avatar(root, route, a)?)
        }
        "search" | "fetch" | "imageSearch" | "webImage" => {
            web::handle(&c.name, &cfg["web"], a, online)
        }
        _ => Err("unsupported_service".into()),
    }
}
impl Services {
    pub(super) fn open(cfg: Value, handle: Handle) -> Result<Self> {
        let mut dir = root().parent().unwrap().join("services");
        if cfg["enabled"] == true {
            let profile = cfg["profile"]
                .as_str()
                .filter(|p| {
                    !p.is_empty()
                        && p.len() <= 64
                        && p.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                })
                .ok_or("invalid_service_profile")?;
            for component in ["", profile] {
                if !component.is_empty() {
                    dir.push(component)
                }
                if !dir.exists() {
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(&dir)
                        .map_err(|_| "service_directory_failed")?
                }
                if dir.canonicalize().ok().as_ref() != Some(&dir)
                    || !dir
                        .metadata()
                        .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0)
                {
                    return Err("invalid_service_directory");
                }
            }
        } else if !cfg.is_null() && cfg["enabled"] != false {
            return Err("invalid_service_config");
        }
        Ok(Self {
            root: dir,
            cfg,
            handle,
            jobs: HashMap::new(),
            receipts: HashMap::new(),
            next: 0,
            turn_images: HashMap::new(),
            astra_turns: HashMap::new(),
            quota: HashMap::new(),
        })
    }
    pub(super) fn project_voice(&self, raw: &mut String) {
        if self.cfg["enabled"] != true {
            return;
        }
        let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if v["ok"] == true && v["config"].is_object() {
            if let Ok(current) = tts_config(&self.root, &self.cfg["voice"], None) {
                v["config"]["voice"] = json!({"enabled":self.cfg["voice"]["enabled"]==true,"tts":voice::config(&current)["config"]});
                *raw = v.to_string();
            }
        }
    }
    pub(super) fn restrict(&self, config: &mut Value) {
        if let Some(p) = config["permissions"].as_object_mut() {
            for spec in service_tools::ALL {
                if self.cfg["enabled"] != true
                    || matches!(
                        spec.route,
                        "astra" | "generate" | "search" | "fetch" | "imageSearch" | "webImage"
                    ) && self.cfg["online"] != true
                    || spec.route == "generate" && self.cfg["imagegen"]["enabled"] != true
                    || spec.route == "astra" && self.cfg["astra"]["enabled"] != true
                {
                    p.remove(spec.flag);
                }
            }
        }
    }
    pub(super) fn busy(&self, id: &str) -> bool {
        !id.is_empty()
            && (self.receipts.contains_key(id) || self.jobs.values().any(|j| j.call.turn == id))
    }
    pub(super) fn media_online(&self) -> bool {
        self.cfg["enabled"] == true && self.cfg["online"] == true
    }
    pub(super) fn working(&self) -> bool {
        !self.jobs.is_empty() || !self.receipts.is_empty()
    }
    pub(super) fn cancel(&mut self, id: &str) {
        for j in self.jobs.values().filter(|j| j.call.turn == id) {
            j.cancel.store(true, Ordering::Release)
        }
        if let Some(r) = self.receipts.remove(id) {
            let _ = reply(r.tx, error("delivery_unknown"));
        }
    }
    pub(super) fn recheck(&self, host: &Host, now: i64) {
        for j in self.jobs.values().filter(|j| j.call.spec.is_some()) {
            if j.call.authorize(host, now).is_err()
                || !j.call.plans.is_empty()
                    && j.call.references(host, now).as_ref() != Ok(&j.call.plans)
            {
                j.cancel.store(true, Ordering::Release);
            }
        }
    }
    pub(super) fn revoke(&self) {
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Release)
        }
    }
    fn budget(&mut self, c: &Call, now: i64, host: &Host) -> Result<()> {
        let cat = c.category();
        if cat.is_empty() || !c.sends() {
            return Ok(());
        }
        if self
            .receipts
            .values()
            .any(|d| d.category == cat && d.quota_key == c.quota_key())
            || self.jobs.values().any(|j| {
                j.call.quota_key() == c.quota_key() && j.call.category() == cat && j.call.sends()
            })
        {
            return Err("media_pending");
        }
        let times = self
            .quota
            .entry((c.quota_key().to_owned(), cat))
            .or_default();
        times.retain(|at| now - *at < 3600000);
        if cat == "image" {
            self.turn_images
                .retain(|id, _| host.bound_key(id).is_some());
            let used = self.turn_images.get(&c.turn).copied().unwrap_or(0);
            return hakimi_continuous::image_request::check_limits(
                now,
                times,
                used,
                host.image_limit(),
            );
        }
        for (name, ms, default) in [("maxPerMinute", 60000, 2), ("maxPerHour", 3600000, 10)] {
            let n = self.cfg["voice"][name].as_u64().unwrap_or(default);
            if n > 0 && times.iter().filter(|t| now - **t < ms).count() >= n as usize {
                return Err("voice_rate_limited");
            }
        }
        Ok(())
    }
    pub(super) fn confirm(
        &mut self,
        id: &str,
        raw: &str,
        voice: Value,
        now: i64,
        host: &mut Host,
    ) -> Result<()> {
        let Some(mut d) = self.receipts.remove(id) else {
            return Ok(());
        };
        let mut data: Value =
            serde_json::from_str(raw).unwrap_or_else(|_| error("invalid_receipt"));
        let accepted = data["sent"] == true || data["sent"].as_u64().is_some_and(|n| n > 0);
        if !id.starts_with("local-") {
            host.record_service(&d.key, &d.name, now, accepted)
        }
        if accepted || data["deliveryUnknown"] == true || data["error"] == "delivery_unknown" {
            if d.category == "image" {
                *self.turn_images.entry(id.into()).or_default() += 1
            }
            if !d.category.is_empty() {
                self.quota
                    .entry((d.quota_key, d.category))
                    .or_default()
                    .push(now)
            }
        }
        if d.category == "voice" {
            d.detail["verified"] = (accepted && voice["verified"] == true).into();
            if voice["readback"].is_string() {
                d.detail["readback"] = voice["readback"].clone()
            }
        }
        if !accepted {
            data["ok"] = false.into();
            if data.get("error").is_none() {
                data["error"] = if data["deliveryUnknown"] == true {
                    "delivery_unknown"
                } else {
                    "send_failed"
                }
                .into()
            }
        }
        if let Some(id) = voice
            .get("messageId")
            .filter(|v| accepted && (v.is_string() || v.is_number()))
        {
            d.detail["messageId"] = id.clone()
        }
        if let Some(fields) = data.as_object_mut() {
            fields.extend(d.detail.as_object().unwrap().clone());
        }
        reply(d.tx, data)
    }
}
impl Drop for Services {
    fn drop(&mut self) {
        self.revoke();
        for (_, j) in self.jobs.drain() {
            let _ = j.thread.join();
        }
    }
}
impl Runtime<'_> {
    pub(super) fn service_request(
        &mut self,
        req: Value,
        tx: Option<Response>,
        now: i64,
    ) -> Result<()> {
        let prepare = (|| -> Result<_> {
            let services = &mut self.services;
            if services.cfg["enabled"] != true {
                return Err("services_disabled");
            }
            if services.jobs.len() >= 8 {
                return Err("service_busy");
            }
            let mut call = Call::from_request(&req, &self.host)?;
            call.authorize(&self.host, now)?;
            if call.sends()
                && self
                    .platform
                    .as_ref()
                    .is_none_or(|p| p.info()["connections"] == 0 && p.info()["mode"] != "hybrid")
            {
                return Err("platform_unavailable");
            }
            if call.route == "tts"
                && call.method == "POST"
                && services
                    .jobs
                    .values()
                    .any(|j| j.call.route == "tts" && j.call.method == "POST")
            {
                return Err("service_busy");
            }
            if call.route == "astra" {
                if services
                    .jobs
                    .values()
                    .any(|j| j.call.route == "astra" && j.call.key == call.key)
                {
                    return Err("astra_busy");
                }
                if services.astra_turns.get(&call.key) == Some(&call.turn) {
                    return Err("astra_already_asked");
                }
            }
            services.budget(&call, now, &self.host)?;
            call.plans = call.references(&self.host, now)?;
            let home = self.pool.as_ref().and_then(|p| p.home(&call.key));
            let reader = self.platform.as_ref().map(Platform::reader);
            let cancel = Arc::new(AtomicBool::new(false));
            let signal = cancel.clone();
            let root = services.root.clone();
            let cfg = services.cfg.clone();
            let h = services.handle.clone();
            services.next = services.next.wrapping_add(1);
            let id = services.next;
            let task = call.clone();
            let worker = thread::Builder::new()
                .name("hakimi-service".into())
                .spawn(move || {
                    service_http::set_cancel(signal.clone());
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run(
                            &task,
                            &root,
                            &cfg,
                            cfg["online"] == true,
                            reader,
                            home,
                            signal,
                        )
                    }))
                    .unwrap_or_else(|_| Err("service_failed".into()))
                    .unwrap_or_else(|e| error(&e));
                    h.emit(Event::Service(id, result));
                })
                .map_err(|_| "service_busy")?;
            if call.route == "astra" {
                services
                    .astra_turns
                    .insert(call.key.clone(), call.turn.clone());
            }
            Ok((id, call, cancel, worker))
        })();
        match prepare {
            Ok((id, call, cancel, thread)) => {
                if call.spec.is_some() {
                    self.publish(&call.key, "tool_call", now, None)
                }
                self.services.jobs.insert(
                    id,
                    Job {
                        call,
                        cancel,
                        thread,
                        tx,
                    },
                );
                Ok(())
            }
            Err(e) => reply(tx, error(e)),
        }
    }
    pub(super) fn service_done(&mut self, id: u64, data: Value, now: i64) -> Result<()> {
        let Some(Job {
            call: c,
            tx,
            cancel,
            thread,
        }) = self.services.jobs.remove(&id)
        else {
            return Ok(());
        };
        let _ = thread.join();
        if cancel.load(Ordering::Acquire)
            || c.authorize(&self.host, now).is_err()
            || c.references(&self.host, now).as_ref() != Ok(&c.plans)
        {
            return reply(tx, error("service_revoked"));
        }
        if c.spec.is_some() && (!c.sends() || data["ok"] == false || data.get("error").is_some()) {
            self.host.record_service(
                &c.key,
                &c.name,
                now,
                data["ok"] != false && data.get("error").is_none(),
            );
            self.publish(&c.key, "tool_result", now, None)
        }
        if !c.sends() || data["ok"] == false || data.get("error").is_some() {
            return reply(tx, data);
        }
        self.send_media(c, tx, data, now)
    }
    pub(super) fn service_receipt(
        &mut self,
        id: &str,
        raw: &str,
        info: Value,
        now: i64,
    ) -> Result<()> {
        // Only a definite rejection allows another bubble. An accepted or
        // uncertain send must never produce a duplicate text reply.
        if info["rejected"] == true
            && self
                .services
                .receipts
                .get(id)
                .is_some_and(|d| d.fallback.is_some())
        {
            let mut d = self.services.receipts.remove(id).unwrap();
            let c = d.fallback.take().unwrap();
            if c.authorize(&self.host, now).is_err() {
                return reply(d.tx, error("service_revoked"));
            }
            return self.send_media(
                c,
                d.tx,
                json!({"fallbackText":true,"fallbackReason":"platform_rejected"}),
                now,
            );
        }
        self.services.confirm(id, raw, info, now, &mut self.host)
    }
    fn send_media(
        &mut self,
        c: Call,
        tx: Option<Response>,
        mut data: Value,
        now: i64,
    ) -> Result<()> {
        let fallback = data["fallbackText"] == true;
        let voice = c.category() == "voice";
        let mut units = 0;
        let caption: String = s(&c.args["caption"])
            .trim()
            .chars()
            .take_while(|ch| {
                units += ch.len_utf16();
                units <= 300
            })
            .collect();
        let segment = if fallback {
            None
        } else if voice {
            data.as_object_mut().and_then(|o| o.remove("segment"))
        } else {
            data.as_object_mut()
                .and_then(|o| o.remove("file"))
                .map(|file| json!({"type":"image","data":{"file":file}}))
        };
        if !fallback && segment.is_none() {
            return reply(tx, error("invalid_service_result"));
        }
        let text = if fallback {
            let plain = hakimi_continuous::voice_text::fallback_text(s(&c.args["text"]));
            if plain.is_empty() {
                return reply(tx, error("empty_fallback"));
            }
            plain
        } else if voice {
            let label = if c.route == "speak" {
                s(&data["cleanText"])
            } else {
                s(&c.args["label"])
            };
            if label.is_empty() {
                "[语音]".to_string()
            } else {
                format!("[语音] {}", label.chars().take(180).collect::<String>())
            }
        } else {
            format!("[图片] {caption}").trim().to_owned()
        };
        let result = if c.spec.is_some() {
            let mut args = json!({"messages":[&text]});
            for k in ["replyToMessageId", "atUserId", "throughSeq"] {
                if let Some(v) = c.args.get(k) {
                    args[k] = v.clone()
                }
            }
            self.host.reserve_media(&c.turn, args, now, self.db)
        } else {
            self.host.service_send(&c.key, "voice", &text, now)
        };
        let mut out = match result {
            Ok(out) => out,
            Err(e) => {
                self.host.record_service(&c.key, &c.name, now, false);
                return reply(tx, error(e));
            }
        };
        let Some(effect) = out.effects.iter_mut().find(|e| {
            matches!(s(&e.value["type"]), "send" | "toolSend")
                && e.value["key"] == c.key
                && (c.turn.is_empty() || e.value["turnId"] == c.turn)
        }) else {
            self.host.record_service(&c.key, &c.name, now, false);
            self.effects(&out, now);
            return reply(
                tx,
                serde_json::from_str(&out.result).unwrap_or_else(|_| error("send_denied")),
            );
        };
        let turn = s(&effect.value["turnId"]).to_owned();
        if let Some(segment) = segment {
            let plan = &mut effect.value["plan"];
            plan["media"] = segment["type"].clone();
            plan["verify"] = c.args.get("verify").cloned().unwrap_or_else(|| {
                if c.route == "manual" {
                    true.into()
                } else {
                    self.services.cfg["voice"]["autoReadback"].clone()
                }
            });
            plan["readback"] = c.args["readback"].clone();
            plan["wire"].as_object_mut().unwrap().remove("forwardNodes");
            let parts = plan["wire"]["bubbles"][0].as_array_mut().unwrap();
            parts.retain(|p| p["type"] != "text");
            parts.push(segment);
            if !caption.is_empty() {
                parts.push(json!({"type":"text","data":{"text":format!("\n{caption}")}}))
            }
        }
        let mut detail = if fallback {
            json!({"verified":false,"text":text})
        } else {
            json!({})
        };
        for k in [
            "bytes",
            "duration",
            "detail",
            "codec",
            "engineUsed",
            "cleanText",
            "fallbackText",
            "elapsedMs",
            "referenceCount",
            "usedFallback",
            "warnings",
        ] {
            if let Some(v) = data.get(k) {
                detail[k] = v.clone()
            }
        }
        if voice {
            for k in [
                "file",
                "via",
                "limits",
                "audioMode",
                "audioProcessing",
                "volume",
                "loudness",
                "readback",
                "processedBytes",
                "fallbackReason",
            ] {
                if let Some(v) = data.get(k) {
                    detail[k] = v.clone()
                }
            }
        }
        self.services.receipts.insert(
            turn,
            Delivery {
                fallback: (c.route == "speak" && !fallback && data["_allowFallback"] == true)
                    .then(|| c.clone()),
                name: c.name.clone(),
                tx,
                detail,
                key: c.key.clone(),
                quota_key: c.quota_key().to_owned(),
                category: if fallback { "" } else { c.category() },
            },
        );
        self.effects(&out, now);
        Ok(())
    }
}
