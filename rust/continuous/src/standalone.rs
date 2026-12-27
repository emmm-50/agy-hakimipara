//! Relocatable local installation. All selectors are profile names, never
//! arbitrary directories, shell snippets, desktop locations or URLs.
pub(crate) mod astra;
pub(crate) mod engines;
mod supervisor;
use crate::{http_console::random_hex, legacy_config, mcp};
use hakimi_continuous::{data_root, legacy_db, open_history, Host, Sessions};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

type Result<T> = io::Result<T>;
fn fail(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
pub fn private_dir(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(path)?
    }
    let m = path.symlink_metadata()?;
    if !m.is_dir()
        || path.canonicalize()? != path
        || (m.mode() & 0o077 != 0 && !path.ends_with(".local-rust"))
    {
        return Err(fail("private_directory_required"));
    }
    Ok(())
}
fn read(path: &Path) -> Result<Value> {
    let mut f = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 || m.len() > 8 << 20 {
        return Err(fail("private_settings_required"));
    }
    let mut raw = vec![];
    f.read_to_end(&mut raw)?;
    serde_json::from_slice(&raw).map_err(|_| fail("invalid_profile_json"))
}
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| fail("invalid_path"))?;
    let tmp = parent.join(random_hex::<12>().map_err(fail)?);
    let mut f = OpenOptions::new()
        .create_new(true)
        .mode(0o600)
        .write(true)
        .open(&tmp)?;
    let result = f
        .write_all(bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn save(path: &Path, v: &Value) -> Result<()> {
    write(path, &serde_json::to_vec_pretty(v)?)
}
fn name(raw: &str) -> Result<&str> {
    if (1..=64).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        Ok(raw)
    } else {
        Err(fail("invalid_profile_name"))
    }
}
fn settings(id: &str) -> PathBuf {
    data_root().join("profiles").join(format!("{id}.json"))
}
pub(crate) fn active() -> Result<String> {
    let v = read(&data_root().join("active.json"))?;
    Ok(name(v["profile"].as_str().unwrap_or_default())?.to_owned())
}
pub(crate) fn console_secret() -> std::result::Result<String, &'static str> {
    let path = data_root().join("console-token");
    if !path.exists() {
        return random_hex::<32>();
    }
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "invalid_console_token")?;
    let m = file.metadata().map_err(|_| "invalid_console_token")?;
    if !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 || m.len() > 130 {
        return Err("invalid_console_token");
    }
    let mut value = String::new();
    file.take(131)
        .read_to_string(&mut value)
        .map_err(|_| "invalid_console_token")?;
    let value = value.trim();
    if !(16..=128).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err("invalid_console_token");
    }
    Ok(value.into())
}
pub(crate) fn permissive_desktop() -> bool {
    active()
        .and_then(|id| read(&settings(&id)))
        .is_ok_and(|v| v["normalSessionPolicy"] == "permissive")
}
fn database(id: &str) -> String {
    format!("profile-{id}.sqlite")
}
fn initial() -> Value {
    json!({"op":"init","config":{
        "policy":{"mode":"reserved2","selfUserId":"","allow":{"group":[],"private":[]},"allowAllWhenEmpty":false},
        "permissions":{"canUseConsole":true,"canPersistConsoleSettings":true,"canReadStatus":true,"canReadUsage":true,"canReadHistory":true,"canReadRecent":true,"canReadUnread":true,
          "canManageVoice":true,"canManageImages":true,"canManageModels":true,"canManageRoles":true,"canManagePermissions":true,
          "canManageWhitelist":true,"canSetWakeConfig":true,"canManageActivity":true,"canManageGateway":true,
          "canManageRuntime":true,"canReadToolLog":true,"canManageSilence":true,"canManageContextGuard":true,"canReadContacts":true},
        "persistConsoleSettings":true,"send":{"auditAllowed":false},"recordUsage":true
    },"runtime":{"synthetic":true,"console":{},"adminMcp":true,"services":{"enabled":true,"profile":"default","voice":{"tts":{"engine":"system"}}}}})
}
fn layout() -> Result<()> {
    private_dir(&data_root())?;
    for sub in ["profiles", "import", "tmp", "history", "r", "services"] {
        private_dir(&data_root().join(sub))?
    }
    Ok(())
}
fn init() -> Result<Value> {
    layout()?;
    if !settings("default").try_exists()? {
        save(&settings("default"), &initial())?
    }
    if !data_root().join("active.json").try_exists()? {
        save(
            &data_root().join("active.json"),
            &json!({"profile":"default"}),
        )?
    }
    Ok(json!({"ok":true,"profile":active()?,"data":data_root()}))
}
fn check_snapshot(id: &str, init: &Value) -> Result<()> {
    if init["sourceSettingsId"].is_string()
        && !data_root().join("history").join(database(id)).is_file()
    {
        return Err(fail("imported_database_missing"));
    }
    if let Some(hash) = init.get("snapshotId") {
        let file = database(id);
        if !data_root().join("history").join(&file).is_file() {
            return Err(fail("imported_database_missing"));
        }
        let db = open_history(Path::new(&file)).map_err(|_| fail("history_open_failed"))?;
        legacy_db::verify_import(
            &db,
            hash.as_str().ok_or_else(|| fail("invalid_snapshot_id"))?,
        )
        .map_err(fail)?;
    }
    Ok(())
}
fn resolved(id: &str) -> Result<Value> {
    let mut cfg = read(&settings(id))?;
    for part in ["model", "onebot"] {
        if cfg["runtime"][part] == "imported" {
            let startup = cfg["config"]["legacyImport"]["startup"][part].clone();
            if !startup.is_object() {
                return Err(fail("legacy_transport_not_configured"));
            }
            cfg["runtime"][part] = startup;
        }
        if cfg["runtime"].get(part).is_some_and(|v| !v.is_object()) {
            return Err(fail("invalid_profile_transport"));
        }
    }
    engines::resolve(&mut cfg)?;
    // Opt in only from a trusted local profile. A narrower operator-supplied
    // catalog always wins over labels recovered from a legacy snapshot.
    let backend = crate::runtime::validate_backend(&cfg["runtime"]["model"]).map_err(fail)?;
    if backend == "agy" && cfg["restoreSessionModels"] == true {
        let selections = cfg["config"]["legacyImport"]["startup"]["modelSelections"].clone();
        let entries = selections
            .as_object()
            .ok_or_else(|| fail("legacy_model_choices_missing"))?;
        for (field, prop) in [
            ("allowedModels", "model"),
            ("allowedEfforts", "reasoningEffort"),
        ] {
            if cfg["config"].get(field).is_none() {
                let values = entries
                    .values()
                    .filter_map(|v| v[prop].as_str())
                    .collect::<std::collections::BTreeSet<_>>();
                cfg["config"][field] = json!(values);
            }
        }
        cfg["config"]["initialSessionModels"] = selections;
    }
    if cfg["runtime"]["synthetic"] != true
        && (cfg["runtime"]["synthetic"] != false
            || !cfg["config"]["policy"]["selfUserId"]
                .as_str()
                .and_then(|id| id.parse::<u64>().ok())
                .is_some_and(|id| id > 0))
    {
        return Err(fail("invalid_profile_identity"));
    }
    if cfg["runtime"]["model"].is_object() && cfg["persistentHome"] == true {
        cfg["runtime"]["model"]["persistentHome"] = true.into();
    }
    if cfg["runtime"]["model"].is_object()
        && !cfg["modelBin"]
            .as_str()
            .map(Path::new)
            .is_some_and(|p| p.is_absolute() && p.is_file())
    {
        return Err(fail("invalid_model_binary"));
    }
    Ok(cfg)
}
fn verify(id: &str, init: &Value) -> Result<()> {
    check_snapshot(id, init)?;
    let db = open_history(Path::new(&database(id))).map_err(|_| fail("history_open_failed"))?;
    let mut host =
        Host::new(Sessions::persistent(db).map_err(|_| fail("session_store_unavailable"))?);
    let mut config = init["config"].clone();
    config
        .as_object_mut()
        .ok_or_else(|| fail("invalid_profile"))?
        .remove("legacyImport");
    host.dispatch(
        json!({"op":"init","now":chrono::Utc::now().timestamp_millis(),"config":config}),
        None,
    )
    .map_err(fail)?;
    Ok(())
}
fn import(batch: &str) -> Result<Value> {
    let id = name(batch)?;
    if id == "default" {
        return Err(fail("reserved_default_profile"));
    }
    let src = data_root().join("import").join(id);
    let mut init = legacy_config::load(&src).map_err(fail)?;
    let mut report = init["config"]["legacyImport"].clone();
    if let Some(o) = report.as_object_mut() {
        o.remove("startup");
    }
    init["runtime"]["console"] = json!({});
    init["runtime"]["adminMcp"] = true.into();
    init["config"]["persistConsoleSettings"] = true.into();
    init["config"]["recordUsage"] = true.into();
    if report["memoryRecall"] == true {
        init["config"]["contextRequest"]["recallFacts"] = true.into();
        init["config"]["contextRequest"]["recallProfiles"] =
            (init["config"]["permissions"]["canRecallProfiles"] == true).into();
    }
    let mut services = init["config"]["legacyImport"]["startup"]["services"].clone();
    if services.is_object() {
        services["enabled"] = true.into();
        services["online"] = false.into();
        init["runtime"]["services"] = services;
    }
    let path = settings(id);
    use sha2::{Digest, Sha256};
    let media = legacy_config::media_digest(&src).map_err(fail)?;
    init["sourceMediaId"] = media.clone().into();
    let fingerprint = |v: &Value| format!("{:x}", Sha256::digest(v.to_string()));
    let mut normalized = init.clone();
    normalized.sort_all_objects();
    let digest = fingerprint(&normalized);
    let existing = path.try_exists()?;
    let old = if existing { read(&path)? } else { Value::Null };
    if existing {
        if old["sourceSettingsId"] != digest {
            // Earlier builds hashed insertion order. Replay the original
            // config key order using only values from the new source.
            let mut legacy = init.clone();
            let mut source = legacy["config"].take();
            let mut ordered = json!({});
            for key in old["config"].as_object().into_iter().flat_map(|o| o.keys()) {
                if let Some(value) = source.as_object_mut().unwrap().shift_remove(key) {
                    ordered[key] = value;
                }
            }
            ordered
                .as_object_mut()
                .unwrap()
                .extend(source.as_object().unwrap().clone());
            legacy["config"] = ordered;
            if old["sourceSettingsId"] != fingerprint(&legacy)
                && old["sourceSettingsId"] != fingerprint(&init)
            {
                return Err(fail("profile_exists_use_new_batch"));
            }
        }
        check_snapshot(id, &old)?;
        if legacy_db::snapshot_id(&src).map_err(fail)?.as_deref() != old["snapshotId"].as_str() {
            return Err(fail("legacy_import_source_changed"));
        }
    }
    let db = open_history(Path::new(&database(id))).map_err(|_| fail("history_open_failed"))?;
    init["sourceSettingsId"] = digest.into();
    // Never re-enter a writing importer for an existing config-only profile.
    let imported = if existing && old["snapshotId"].is_null() {
        json!({"configOnly":true,"alreadyImported":true})
    } else {
        match legacy_db::import(&src, &db) {
            Ok(v) => v,
            Err(e) if e == "empty_import_snapshot" => json!({"configOnly":true}),
            Err(e) => return Err(fail(e)),
        }
    };
    if imported["snapshotId"].is_string() {
        init["snapshotId"] = imported["snapshotId"].clone()
    }
    if existing && old["snapshotId"] != init["snapshotId"] {
        return Err(fail("legacy_import_source_changed"));
    }
    if serde_json::to_vec_pretty(&init)?.len() > 8 << 20 {
        return Err(fail("profile_too_large"));
    }
    if !existing && (imported["sourcePaused"] == true || report["sourceConfigPaused"] == true) {
        db.execute_batch("CREATE TABLE IF NOT EXISTS console_restrictions_v1(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL)").map_err(|_|fail("settings_store_failed"))?;
        let body =
            json!({"disabled":[],"matrix":{},"paused":true,"judge":init["config"]["silenceJudge"]});
        db.execute(
            "INSERT OR IGNORE INTO console_restrictions_v1 VALUES(1,?)",
            [body.to_string()],
        )
        .map_err(|_| fail("settings_store_failed"))?;
    }
    drop(db);
    let (audio, avatar) = if existing {
        (
            old["importedAudio"].as_u64().unwrap_or(0),
            old["importedAvatar"] == true,
        )
    } else {
        verify(id, &init)?;
        let target = data_root().join("services").join(id);
        let mut count = 0;
        let mut avatar = false;
        let published = (|| -> Result<()> {
            count = legacy_config::copy_audio(&src, &target).map_err(fail)? as u64;
            avatar = legacy_config::copy_avatar(&src, &target).map_err(fail)?;
            if legacy_config::media_digest(&src).map_err(fail)? != media {
                return Err(fail("legacy_media_changed"));
            }
            init["importedAudio"] = count.into();
            init["importedAvatar"] = avatar.into();
            if serde_json::to_vec_pretty(&init)?.len() > 8 << 20 {
                return Err(fail("profile_too_large"));
            }
            save(&path, &init)
        })();
        if let Err(e) = published {
            // Both publishers use NOREPLACE. Only roll back this invocation.
            if avatar {
                let _ = fs::remove_file(target.join("self-image"));
            }
            if count > 0 {
                let _ = fs::remove_dir_all(target.join("audio"));
            }
            return Err(e);
        }
        (count, avatar)
    };
    Ok(
        json!({"ok":true,"profile":id,"active":active()?==id,"configuration":report,"database":imported,"audioFiles":audio,"avatar":avatar}),
    )
}
pub(crate) fn credential_home(key: &str) -> Result<PathBuf> {
    let (kind, user) = key
        .split_once(':')
        .ok_or_else(|| fail("invalid_model_scope"))?;
    if !matches!(kind, "private" | "group")
        || user.len() > 20
        || user.starts_with('0')
        || user.is_empty()
        || !user.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(fail("invalid_model_scope"));
    }
    let mut root = data_root();
    for part in ["model-homes".into(), active()?, format!("{kind}-{user}")] {
        root.push(part);
        private_dir(&root)?;
    }
    Ok(root)
}
fn export() -> Result<Value> {
    let root = data_root().parent().unwrap().to_owned();
    if data_root().ends_with(".local-rust") {
        return Err(fail("export_only_from_release_copy"));
    }
    let bin = std::env::current_exe()?;
    let exe = bin
        .to_str()
        .ok_or_else(|| fail("invalid_executable_name"))?;
    let cmd = format!("'{}' --client-guard", exe.replace('\'', "'\"'\"'"));
    let manifest = json!({"mcpServers":{"console":{"command":exe,"args":["--desktop-mcp"]}}});
    let matcher = env!("HAKIMI_HOOK_MATCHER");
    let hooks = json!({"qq-cat-client-sandbox":{"PreToolUse":[{"matcher":matcher,"hooks":[{"type":"command","command":cmd,"timeout":10}]}]}});
    for file in [
        "plugin.json",
        "mcp_config.json",
        "hooks.json",
        "LICENSE",
        "NOTICE.md",
        "ext-apps.LICENSE",
        "ext-apps.NOTICE",
    ] {
        if root.join(file).exists() && !root.join(".hakimi-portable").is_file() {
            return Err(fail("unmanaged_plugin_directory"));
        }
    }
    init()?;
    write(&root.join(".hakimi-portable"), b"rust\n")?;
    save(
        &root.join("plugin.json"),
        &json!({"name":"agy-hakimipara","displayName":"QQ 控制台","version":"2.8.0","description":"Rust 独立桥接与控制台"}),
    )?;
    save(&root.join("mcp_config.json"), &manifest)?;
    save(&root.join("hooks.json"), &hooks)?;
    write(&root.join("LICENSE"), include_bytes!("../../../LICENSE"))?;
    write(
        &root.join("NOTICE.md"),
        include_bytes!("../../../NOTICE.md"),
    )?;
    write(
        &root.join("ext-apps.LICENSE"),
        include_bytes!("../vendor/ext-apps/LICENSE"),
    )?;
    write(
        &root.join("ext-apps.NOTICE"),
        include_bytes!("../vendor/ext-apps/NOTICE"),
    )?;
    Ok(json!({"ok":true,"package":root,"installed":false}))
}
pub fn command() -> Option<Result<()>> {
    let argv: Vec<_> = std::env::args().skip(1).collect();
    let op = argv.first()?.as_str();
    if !matches!(
        op,
        "--init"
            | "--model-home"
            | "--import"
            | "--use"
            | "--export-plugin"
            | "--start"
            | "--serve"
            | "--stop"
            | "--restart"
            | "--console"
            | "--status"
            | "--doctor"
            | "--desktop-mcp"
            | "--client-guard"
            | "--help"
    ) {
        return None;
    }
    Some((|| {
        if argv.len()
            != if matches!(op, "--import" | "--use" | "--model-home") {
                2
            } else {
                1
            }
        {
            return Err(fail("invalid_arguments"));
        }
        let v = match op {
            "--help" => {
                println!("hakimi-continuous --init | --import BATCH | --use PROFILE | --model-home KEY | --export-plugin | --serve | --start | --status | --console | --restart | --stop | --doctor | --desktop-mcp\nJSONL: --runtime | --host | --sessions [--history-db NAME --persist-sessions]");
                return Ok(());
            }
            "--init" => init()?,
            "--model-home" => {
                layout()?;
                json!({"ok":true,"home":credential_home(&argv[1])?})
            }
            "--export-plugin" => export()?,
            "--serve" => return supervisor::serve(),
            "--start" => supervisor::start()?,
            "--desktop-mcp" => {
                // Only the exported, explicitly invoked desktop entry may start
                // its adjacent copy. A stopped instance stays stopped on reconnect.
                if std::env::var_os("QQ_BRIDGE_SELF_KEY").is_some()
                    || std::env::current_dir()?.starts_with(crate::runtime::root())
                {
                    return Err(fail("model_workspace_denied"));
                }
                let id = active()?;
                if data_root()
                    .parent()
                    .unwrap()
                    .join(".hakimi-portable")
                    .is_file()
                    && !data_root().join("service-owned").is_file()
                {
                    supervisor::start()?;
                }
                return mcp::desktop(|| {
                    let v = supervisor::request("admin")?;
                    if v["profile"] != id {
                        return Err(fail("desktop_profile_changed"));
                    }
                    v["socket"]
                        .as_str()
                        .map(PathBuf::from)
                        .ok_or_else(|| fail("console_unavailable"))
                });
            }
            "--client-guard" => return crate::guard::client(),
            "--import" | "--use" => {
                layout()?;
                let _lock = supervisor::lock()?;
                init()?;
                if op == "--import" {
                    import(&argv[1])?
                } else {
                    let id = name(&argv[1])?;
                    verify(id, &resolved(id)?)?;
                    let selected = json!({"profile":id});
                    save(&data_root().join("active.json"), &selected)?;
                    json!({"ok":true,"profile":id})
                }
            }
            "--doctor" => {
                let id = active()?;
                let cfg = resolved(&id)?;
                let db_path = data_root().join("history").join(database(&id));
                let running =
                    supervisor::request("status").unwrap_or_else(|_| json!({"running":false}));
                if running["running"] != true {
                    let _lock = supervisor::lock()?;
                    verify(&id, &cfg)?
                }
                json!({"ok":true,"profile":id,"history":db_path.is_file(),"runtime":running,"modelBackend":cfg["runtime"]["model"].as_object().map(|m|m.get("backend").and_then(Value::as_str).unwrap_or("agy")),"modelConfigured":cfg["runtime"]["model"].is_object(),"onebotConfigured":cfg["runtime"]["onebot"].is_object(),"online":cfg["runtime"]["services"]["online"]==true,"ffmpeg":Path::new("/usr/bin/ffmpeg").is_file(),"ffprobe":Path::new("/usr/bin/ffprobe").is_file()})
            }
            "--status" => match supervisor::request("status") {
                Err(e) if e.to_string() == "instance_not_running" => {
                    json!({"ok":true,"running":false})
                }
                result => result?,
            },
            _ => supervisor::request(&op[2..])?,
        };
        println!("{v}");
        Ok(())
    })())
}

pub(crate) fn persist_gateway(cfg: &Value) -> Result<()> {
    let path = settings(&active()?);
    let mut init = read(&path)?;
    if cfg.is_null() {
        init["runtime"]
            .as_object_mut()
            .ok_or_else(|| fail("invalid_profile"))?
            .remove("onebot");
    } else if cfg.get("_auth").is_some() {
        return Err(fail("invalid_platform_auth"));
    } else {
        init["runtime"]["onebot"] = cfg.clone();
    }
    save(&path, &init)
}
pub(crate) fn restart() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(350));
        let _ = supervisor::request("restart");
    });
}

pub(crate) fn persist_stream(stream: bool) -> Result<()> {
    let path = settings(&active()?);
    let mut init = read(&path)?;
    // The running process is AGY even if a different backend is pending.
    if !engines::native(&init, "agy") {
        if !init["modelBackends"]["agy"].is_object() {
            return Err(fail("model_not_configured"));
        }
        init["modelBackends"]["agy"]["mode"] = if stream { "stream" } else { "print" }.into();
        return save(&path, &init);
    }
    if init["runtime"]["model"] == "imported" {
        init["runtime"]["model"] = init["config"]["legacyImport"]["startup"]["model"].clone();
    }
    if !init["runtime"]["model"].is_object() {
        return Err(fail("model_not_configured"));
    }
    init["runtime"]["model"]["mode"] = if stream { "stream" } else { "print" }.into();
    save(&path, &init)
}
