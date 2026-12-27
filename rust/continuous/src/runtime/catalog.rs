//! Only the managed bridge may refresh catalogs. The browser supplies a
//! backend name, never a path, an account identifier or command arguments.
use super::*;
use crate::standalone::{self, engines};
use nix::{
    sys::signal::{killpg, Signal},
    unistd::Pid,
};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

const LIMIT: usize = 2 << 20;

fn output(mut cmd: Command) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| "catalog_spawn_failed")?;
    let stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if reader.is_finished() => {
                let bytes = reader
                    .join()
                    .ok()
                    .and_then(|r| r.ok())
                    .ok_or("catalog_failed")?;
                if status.success() && bytes.len() <= LIMIT {
                    return Ok(bytes);
                }
                return Err("catalog_failed");
            }
            Ok(_) if start.elapsed() < Duration::from_secs(15) => {
                thread::sleep(Duration::from_millis(40))
            }
            _ => {
                let _ = killpg(Pid::from_raw(child.id() as i32), Signal::SIGKILL);
                let _ = child.wait();
                return Err("catalog_timeout");
            }
        }
    }
}

pub(super) struct Listing {
    models: Value,
    preview: bool,
}

fn probe(source: &engines::Source) -> Result<Listing> {
    let mut preview = false;
    let dir = Workspace::create()?;
    let backend = source.backend;
    let root = standalone::credential_home(&source.scope).map_err(|_| "invalid_model_home")?;
    let home = if backend == Backend::Agy {
        root
    } else {
        root.join(backend.name())
    };
    standalone::private_dir(&home).map_err(|_| "invalid_model_home")?;
    let mut cmd = Command::new(&source.bin);
    cmd.env_clear()
        .current_dir(&dir.0)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("TZ", "Asia/Shanghai")
        .env("TMPDIR", &dir.0)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"));
    local_proxy(&mut cmd);
    let mut models = serde_json::Map::new();
    let mut add = |id: &str, levels: Value| {
        if Host::valid_model_label(id) && levels.as_array().is_some_and(|v| !v.is_empty()) {
            models.insert(id.to_owned(), levels);
        }
    };
    match backend {
        Backend::Agy => {
            cmd.env("AGY_HOME", &home)
                .env("BOT_AGY_HOME", &home)
                .arg("models");
            let bytes = output(cmd)?;
            for line in std::str::from_utf8(&bytes)
                .map_err(|_| "invalid_catalog")?
                .lines()
            {
                if let Some((id, _)) = line.split_once('\t') {
                    let level = id
                        .rsplit_once('-')
                        .map(|(_, v)| v)
                        .filter(|e| matches!(*e, "low" | "medium" | "high" | "xhigh" | "max"))
                        .unwrap_or("none");
                    add(id, json!([level]));
                }
            }
        }
        Backend::Codex => {
            let store = home.join(".codex");
            standalone::private_dir(&store).map_err(|_| "invalid_model_home")?;
            if store.join("config.toml").exists() {
                return Err("catalog_login_required");
            }
            cmd.env("CODEX_HOME", &store).args([
                "debug",
                "models",
                "--disable",
                "plugins",
                "--disable",
                "apps",
                "--disable",
                "hooks",
                "--disable",
                "memories",
                "-c",
                "skills.bundled.enabled=false",
                "-c",
                "features.skip_host_skill_discovery=true",
            ]);
            if !store.join("auth.json").is_file() {
                preview = true;
                cmd.arg("--bundled");
            }
            let body: Value =
                serde_json::from_slice(&output(cmd)?).map_err(|_| "invalid_catalog")?;
            for entry in body["models"].as_array().ok_or("invalid_catalog")? {
                if entry["visibility"] != "list" {
                    continue;
                }
                let mut efforts = vec!["none"];
                for row in entry["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if let Some(level) = row["effort"]
                        .as_str()
                        .filter(|e| backend.efforts().contains(e) && !efforts.contains(e))
                    {
                        efforts.push(level);
                    }
                }
                add(entry["slug"].as_str().unwrap_or(""), json!(efforts));
            }
        }
        Backend::Dsh => {
            // DSH headless has no list command. Its deepseek-official adapter
            // lists models at the provider origin with the API-key header.
            let key = model::dsh::api_key(&home)?;
            let response = crate::service_http::request(
                "https://api.deepseek.com/models",
                "GET",
                &[("x-api-key", &key)],
                &[],
                LIMIT,
                15,
            )
            .map_err(|_| "catalog_failed")?;
            if response.status != 200 {
                return Err("catalog_failed");
            }
            let body: Value =
                serde_json::from_slice(&response.body).map_err(|_| "invalid_catalog")?;
            for entry in body["data"].as_array().ok_or("invalid_catalog")? {
                add(entry["id"].as_str().unwrap_or(""), json!(backend.efforts()));
            }
        }
    }
    if models.is_empty() || models.len() > 512 {
        return Err("invalid_catalog");
    }
    Ok(Listing {
        models: Value::Object(models),
        preview,
    })
}

impl Runtime<'_> {
    pub(super) fn refresh_catalog(&mut self, name: &str, request: Value, tx: Response) {
        let start = || -> Result<_> {
            if !self.managed
                || !self.host.service_console("canManageModels", "", false)
                || !self.host.service_console("canReadStatus", "", false)
            {
                return Err("console_denied");
            }
            if name != "agy" && !self.host.service_console("canManageRuntime", "", false) {
                return Err("console_denied");
            }
            let src = self.engines.source(name)?;
            if !self
                .host
                .service_console("canReadStatus", &src.scope, false)
            {
                return Err("console_denied");
            }
            if self.catalog_busy {
                return Err("catalog_busy");
            }
            let reply = tx.clone();
            let handle = self.handle.clone();
            thread::Builder::new()
                .name("model-catalog".into())
                .spawn(move || {
                    let result =
                        std::panic::catch_unwind(|| probe(&src)).unwrap_or(Err("catalog_failed"));
                    handle.emit(Event::Catalog(src, result, request, reply));
                })
                .map_err(|_| "catalog_busy")?;
            Ok(())
        };
        match start() {
            Ok(()) => self.catalog_busy = true,
            Err(e) => {
                let _ = tx.try_send(Err(e));
            }
        }
    }

    pub(super) fn catalog_done(
        &mut self,
        src: engines::Source,
        result: Result<Listing>,
        mut request: Value,
        tx: Response,
        now: i64,
    ) -> Result<()> {
        self.catalog_busy = false;
        let result = result.and_then(|data| {
            if !self.host.service_console("canManageModels", "", false)
                || src.backend != Backend::Agy
                    && !self.host.service_console("canManageRuntime", "", false)
                || !self
                    .host
                    .service_console("canReadStatus", &src.scope, false)
            {
                return Err("console_denied");
            }
            if data.preview {
                // A bundled CLI catalog is informational. Never admit it to
                // the set used for validating a save, even temporarily.
                let _ = tx.try_send(Ok(json!({"ok":true,"preview":data.models}).to_string()));
                return Ok(false);
            }
            self.engines.update(&src, data.models)?;
            if src.backend == Backend::Agy
                && self
                    .pool
                    .as_ref()
                    .is_some_and(|p| p.backend() == Backend::Agy)
            {
                self.host.set_agy_catalog(self.engines.agy());
            }
            Ok(true)
        });
        if matches!(result, Ok(false)) {
            return Ok(());
        }
        if let Err(err) = result {
            let _ = tx.try_send(Err(err));
            return Ok(());
        }
        request["request"]["query"]
            .as_object_mut()
            .unwrap()
            .remove("refresh");
        self.event(Event::Rpc(request, tx), now)
    }
}
