//! Read only explicitly supported files from one import batch. No current
//! directory fallback, link following, chat database reads or live session restoration.
use super::*;
use nix::{
    errno::Errno,
    fcntl::{open, openat, OFlag},
    sys::stat::Mode,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
};

fn flags() -> OFlag {
    OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK
}
fn child(parent: &OwnedFd, leaf: &str, dir: bool) -> Result<Option<OwnedFd>, String> {
    let flags = if dir {
        flags() | OFlag::O_DIRECTORY
    } else {
        flags()
    };
    match openat(parent, leaf, flags, Mode::empty()) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::ENOENT) => Ok(None),
        Err(_) => Err("invalid_import_entry".into()),
    }
}
fn read(dir: &OwnedFd, file: &str, limit: u64) -> Result<Option<String>, String> {
    let Some(fd) = child(dir, file, false)? else {
        return Ok(None);
    };
    let file = File::from(fd);
    let m = file.metadata().map_err(|_| "legacy_metadata_failed")?;
    if !m.is_file() || m.nlink() != 1 || m.len() > limit {
        return Err("invalid_import_file".into());
    }
    let mut raw = String::with_capacity(m.len() as usize);
    file.take(limit + 1)
        .read_to_string(&mut raw)
        .map_err(|_| "invalid_legacy_text")?;
    if raw.len() as u64 != m.len() {
        return Err("legacy_file_changed".into());
    }
    Ok(Some(raw.trim_start_matches('\u{feff}').to_string()))
}
fn parse(raw: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| "invalid_legacy_json".into())
}
fn bound_session(scope: &str, sid: &str) -> bool {
    let Some((kind, n)) = scope.split_once(':') else {
        return false;
    };
    let prefix = format!("qqb-{}-{n}", if kind == "group" { "g" } else { "p" });
    sid == prefix
        || sid
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_prefix('-'))
            .is_some_and(|suffix| {
                suffix.len() == 32
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
}

fn model_selection(record: &Value, fallback: &str) -> Option<Value> {
    let model = record["model"].as_str()?.trim();
    if !model
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || model.len() > 128
        || model.contains("..")
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        || sensitive(model)
        || sensitive_name(model)
        || ["qqb-", "sk-", "ghp_", "github_pat_", "aiza", "eyj", "ya29."]
            .iter()
            .any(|prefix| {
                model
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            })
        || !model.bytes().any(|b| b.is_ascii_alphabetic())
        || model.len() >= 32 && model.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        return None;
    }
    // AGY ignores the separate effort argument for a model with an effort suffix.
    let name = model.to_ascii_lowercase();
    let embedded = name
        .rsplit_once('-')
        .map(|(_, level)| level)
        .filter(|level| matches!(*level, "low" | "medium" | "high" | "xhigh" | "max"));
    let level = if let Some(level) = embedded {
        level.to_string()
    } else {
        let raw = match &record["effort"] {
            Value::Null => fallback,
            Value::String(s) => s.as_str(),
            _ => return None,
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "off" | "default" => "none".to_owned(),
            e @ ("low" | "medium" | "high" | "xhigh") => e.to_owned(),
            _ => return None,
        }
    };
    Some(json!({"model":model,"reasoningEffort":level}))
}

pub(super) struct Batch {
    dir: OwnedFd,
    state: Option<OwnedFd>,
    pub profile: String,
}
impl Batch {
    pub fn open(source: &Path) -> Result<Self, String> {
        let root = hakimi_continuous::data_root();
        let profile = source
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
            .ok_or("invalid_import_batch")?;
        if source != root.join("import").join(profile)
            || root.canonicalize().ok().as_deref() != Some(root.as_path())
        {
            return Err("invalid_import_root".into());
        }
        let root = open(&root, flags() | OFlag::O_DIRECTORY, Mode::empty())
            .map_err(|_| "invalid_import_root")?;
        let import = child(&root, "import", true)?.ok_or("missing_import_root")?;
        let dir = child(&import, profile, true)?.ok_or("missing_import_batch")?;
        let state = child(&dir, "state", true)?;
        Ok(Self {
            dir,
            state,
            profile: profile.to_owned(),
        })
    }
    pub fn config(&self) -> Result<Value, String> {
        parse(&read(&self.dir, "config.json", 1 << 20)?.ok_or("missing_legacy_config")?)
    }
    pub fn state(&self, file: &str) -> Result<Value, String> {
        if let Some(dir) = &self.state {
            if let Some(raw) = read(dir, file, 1 << 20)? {
                return parse(&raw);
            }
        }
        Ok(json!({}))
    }
    // A global selectModel also stamped modelExplicit on live sessions. These
    // are candidates for review only, never durable per-chat overrides.
    pub(super) fn model_selections(&self, config: &Value) -> Result<Value, String> {
        let Some(dir) = &self.state else {
            return Ok(json!({}));
        };
        let Some(mapping) = read(dir, "sessions.json", 8 << 20)? else {
            return Ok(json!({}));
        };
        let Some(agy) = read(dir, "agy-sessions.json", 8 << 20)? else {
            return Ok(json!({}));
        };
        let mapping = parse(&mapping)?;
        let agy = parse(&agy)?;
        let p = &config["policy"];
        let (Some(sessions), Some(records), Some(mode)) = (
            mapping["sessions"].as_object(),
            agy["sessions"].as_object(),
            p["mode"].as_str(),
        ) else {
            return Ok(json!({}));
        };
        if p["enabled"] != true
            || !matches!(mode, "chat" | "reserved" | "reserved2" | "closed-agent")
        {
            return Ok(json!({}));
        }
        let closed = mode == "closed-agent";
        let state = if closed {
            self.state("mode.json")?
        } else {
            Value::Null
        };
        let preset = if closed {
            state["closedAgentPreset"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("standard")
        } else {
            config["agentPreset"].as_str().unwrap_or("")
        };
        if !matches!(preset, "qq-chat" | "qq-chat-v2" | "standard") {
            return Ok(json!({}));
        }
        let Some(default) = model_selection(config, "low") else {
            return Ok(json!({}));
        };
        let fallback = config["effort"].as_str().unwrap_or("low");
        let mut unique = std::collections::HashSet::new();
        let mut duplicate = std::collections::HashSet::new();
        for sid in sessions.values().filter_map(Value::as_str) {
            if !unique.insert(sid) {
                duplicate.insert(sid);
            }
        }
        let mut candidates = std::collections::BTreeMap::new();
        for (key, entry) in sessions {
            let Some(sid) = entry.as_str() else { continue };
            if duplicate.contains(sid)
                || !bound_session(key, sid)
                || policy::scope(key, p).as_deref() != Some(key.as_str())
            {
                continue;
            }
            let Some(record) = records.get(sid) else {
                continue;
            };
            if record["modelExplicit"] != true
                || (!record["agentPreset"].is_null() && record["agentPreset"] != preset)
            {
                continue;
            }
            let Some(signature) = mapping["sessionPolicies"][key.as_str()]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            else {
                continue;
            };
            if signature.as_array().map(Vec::len) != Some(3)
                || signature[0] != mode
                || signature[1] != preset
            {
                continue;
            }
            if closed {
                let owner = signature[2]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| signature[2].as_u64().map(|n| n.to_string()));
                if owner.is_none() || owner.as_deref() != p["ownerQQ"].as_str() {
                    continue;
                }
            } else if !signature[2].is_null() {
                continue;
            }
            if let Some(value) = model_selection(record, fallback).filter(|v| v != &default) {
                candidates.insert(key, value);
            }
        }
        Ok(json!(candidates))
    }
    pub fn vocabulary(&self, style: bool) -> Result<Vec<Value>, String> {
        let Some(state) = self.state.as_ref() else {
            return Ok(vec![]);
        };
        let name = if style {
            "group-styles.json"
        } else {
            "slang.json"
        };
        let Some(raw) = read(state, name, 8 << 20)? else {
            return Ok(vec![]);
        };
        let mut v: Value = serde_json::from_str(&raw).map_err(|_| "invalid_legacy_vocabulary")?;
        if style && v.is_object() {
            v = take(&mut v, "items")
        }
        let Value::Array(rows) = v else {
            return Err("invalid_legacy_vocabulary".into());
        };
        Ok(rows)
    }
    pub fn roles(&self, report: &mut Report) -> Result<Value, String> {
        let mut roles = json!({});
        let Some(dir) = child(&self.dir, "roles", true)? else {
            return Ok(roles);
        };
        let entries = sorted_entries(&dir).map_err(|_| "legacy_roles_unavailable")?;
        let mut total = 0;
        for item in entries {
            let file = item.file_name();
            let Some(name) = file.to_str().and_then(|s| s.strip_suffix(".md")) else {
                continue;
            };
            if name.eq_ignore_ascii_case("readme") {
                continue;
            }
            if !role_name(name) || sensitive_name(name) {
                report.unsupported += 1;
                continue;
            }
            let raw =
                read(&dir, file.to_str().unwrap(), 65536)?.ok_or("legacy_role_unavailable")?;
            let text = raw.trim();
            if text.is_empty() {
                report.unsupported += 1;
                continue;
            }
            if sensitive(text) {
                report.sensitive += 1;
                continue;
            }
            total += text.len();
            if total > 2 * 1024 * 1024 || roles.as_object().unwrap().len() >= 128 {
                return Err("legacy_role_limit".into());
            }
            roles[name] = text.replace("\r\n", "\n").into()
        }
        Ok(roles)
    }
}

fn role_name(s: &str) -> bool {
    let upper = s.to_ascii_uppercase();
    !s.is_empty()
        && s.encode_utf16().count() <= 40
        && !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '一'..='鿿'))
}

fn make_dir(parent: &OwnedFd, name: &str) -> Result<OwnedFd, String> {
    nix::sys::stat::mkdirat(parent, name, Mode::S_IRWXU)
        .map_err(|_| "audio_directory_create_failed")?;
    child(parent, name, true)?.ok_or_else(|| "audio_directory_missing".into())
}

fn sorted_entries(dir: &OwnedFd) -> std::io::Result<Vec<fs::DirEntry>> {
    let mut entries = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_cached_key(fs::DirEntry::file_name);
    Ok(entries)
}

fn new_file(to: &OwnedFd, name: &str) -> Result<File, String> {
    openat(
        to,
        name,
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )
    .map(File::from)
    .map_err(|_| "legacy_media_create_failed".into())
}

fn header(digest: &mut Sha256, path: &str, len: u64) {
    digest.update((path.len() as u64).to_be_bytes());
    digest.update(path.as_bytes());
    digest.update(len.to_be_bytes());
}

fn unchanged(input: &File, before: &fs::Metadata, bytes: u64) -> bool {
    input.metadata().is_ok_and(|after| {
        bytes == before.len()
            && after.nlink() == 1
            && after.len() == before.len()
            && after.ctime() == before.ctime()
            && after.ctime_nsec() == before.ctime_nsec()
    })
}

enum Sink<'a> {
    Copy(&'a OwnedFd),
    Digest(&'a mut Sha256),
}

fn walk_audio(
    from: &OwnedFd,
    mut sink: Sink<'_>,
    prefix: &str,
    depth: usize,
) -> Result<usize, String> {
    if depth > 64 {
        return Err("legacy_audio_nesting_limit".into());
    }
    let entries = sorted_entries(from).map_err(|_| "legacy_audio_unavailable")?;
    let mut count = 0;
    for item in entries {
        let name = item.file_name();
        let name = name
            .to_str()
            .filter(|v| !v.contains(['\\', ':']))
            .ok_or("invalid_audio_filename")?;
        let kind = item
            .file_type()
            .map_err(|_| "legacy_audio_metadata_failed")?;
        if kind.is_dir() {
            let sub = child(from, name, true)?.ok_or("legacy_audio_changed")?;
            let relative = format!("{prefix}/{name}");
            count += match &mut sink {
                Sink::Copy(dir) => walk_audio(
                    &sub,
                    Sink::Copy(&make_dir(dir, name)?),
                    &relative,
                    depth + 1,
                )?,
                Sink::Digest(hash) => walk_audio(&sub, Sink::Digest(hash), &relative, depth + 1)?,
            };
            continue;
        }
        if !kind.is_file() {
            return Err("legacy_audio_not_regular".into());
        }
        let input = File::from(child(from, name, false)?.ok_or("legacy_audio_changed")?);
        let m = input
            .metadata()
            .map_err(|_| "legacy_audio_metadata_failed")?;
        if !m.is_file() || m.nlink() != 1 {
            return Err("legacy_audio_not_regular".into());
        }
        if !hakimi_continuous::voice_text::is_audio_file(name) {
            continue;
        }
        if m.len() == 0 || m.len() > 64 << 20 {
            return Err("invalid_legacy_audio_size".into());
        }
        let mut reader = (&input).take(m.len() + 1);
        let bytes = match &mut sink {
            Sink::Copy(dir) => {
                let mut out = new_file(dir, name)?;
                let n = std::io::copy(&mut reader, &mut out).map_err(|_| "audio_copy_failed")?;
                out.sync_all().map_err(|_| "audio_copy_failed")?;
                n
            }
            Sink::Digest(hash) => {
                header(hash, &format!("{prefix}/{name}"), m.len());
                std::io::copy(&mut reader, &mut **hash).map_err(|_| "legacy_audio_read_failed")?
            }
        };
        if !unchanged(&input, &m, bytes) {
            return Err("legacy_audio_changed".into());
        }
        count += 1;
    }
    Ok(count)
}

fn target_batch(source: &Path, target: &Path) -> Result<Batch, String> {
    let batch = Batch::open(source)?;
    let data = hakimi_continuous::data_root();
    if target != data.join("services").join(&batch.profile) {
        return Err("invalid_media_target".into());
    }
    Ok(batch)
}

fn destination(batch: &Batch) -> Result<OwnedFd, String> {
    let data = hakimi_continuous::data_root();
    let root = open(&data, flags() | OFlag::O_DIRECTORY, Mode::empty())
        .map_err(|_| "invalid_import_root")?;
    let services = child(&root, "services", true)?.ok_or("missing_services_directory")?;
    match child(&services, &batch.profile, true)? {
        Some(fd) => Ok(fd),
        None => make_dir(&services, &batch.profile),
    }
}

/// Publish a complete library atomically, never merge into a live directory.
/// The caller owns idempotence checks for an existing profile.
pub fn copy_audio(source: &Path, target: &Path) -> Result<usize, String> {
    use nix::fcntl::{renameat2, RenameFlags};
    let batch = target_batch(source, target)?;
    let Some(audio) = child(&batch.dir, "audio", true)? else {
        return Ok(0);
    };
    let dest = destination(&batch)?;
    if child(&dest, "audio", true)?.is_some() {
        return Err("audio_already_exists".into());
    }
    let temp = format!(".audio-{}", crate::http_console::random_hex::<12>()?);
    let staging = make_dir(&dest, &temp)?;
    let result = walk_audio(&audio, Sink::Copy(&staging), "audio", 0).and_then(|n| {
        if n > 0 {
            renameat2(
                &dest,
                temp.as_str(),
                &dest,
                "audio",
                RenameFlags::RENAME_NOREPLACE,
            )
            .map_err(|_| "audio_publish_failed")?;
        }
        Ok(n)
    });
    if !matches!(result,Ok(n) if n>0) {
        let _ = fs::remove_dir_all(format!("/proc/self/fd/{}/{temp}", dest.as_raw_fd()));
    }
    result
}

// The built-in avatar is already embedded in the binary. Only the first
// matching override from the imported assets directory belongs to the batch.
fn avatar(batch: &Batch) -> Result<Option<(&'static str, Vec<u8>)>, String> {
    let Some(assets) = child(&batch.dir, "assets", true)? else {
        return Ok(None);
    };
    for (name, mime) in [
        ("cat-avatar.png", "image/png"),
        ("cat-avatar.jpg", "image/jpeg"),
    ] {
        let Some(fd) = child(&assets, name, false)? else {
            continue;
        };
        let input = File::from(fd);
        let m = input
            .metadata()
            .map_err(|_| "legacy_avatar_metadata_failed")?;
        if !m.is_file() || m.nlink() != 1 || m.len() == 0 || m.len() > 8 << 20 {
            return Err("invalid_legacy_avatar".into());
        }
        let mut bytes = Vec::with_capacity(m.len() as usize);
        (&input)
            .take(m.len() + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "legacy_avatar_read_failed")?;
        if !unchanged(&input, &m, bytes.len() as u64) {
            return Err("legacy_avatar_changed".into());
        }
        if crate::imagegen::mime(&bytes) != Ok(mime) {
            return Err("invalid_legacy_avatar".into());
        }
        return Ok(Some((name, bytes)));
    }
    Ok(None)
}

/// Hash only the relative names and bytes that would actually be copied.
/// Enumeration order, permissions, timestamps and the batch name are excluded.
pub fn media_digest(source: &Path) -> Result<String, String> {
    let batch = Batch::open(source)?;
    let mut digest = Sha256::new();
    if let Some(audio) = child(&batch.dir, "audio", true)? {
        walk_audio(&audio, Sink::Digest(&mut digest), "audio", 0)?;
    }
    if let Some((name, bytes)) = avatar(&batch)? {
        header(&mut digest, &format!("assets/{name}"), bytes.len() as u64);
        digest.update(bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub fn copy_avatar(source: &Path, target: &Path) -> Result<bool, String> {
    use nix::{
        fcntl::{renameat2, RenameFlags},
        unistd::{unlinkat, UnlinkatFlags},
    };
    let batch = target_batch(source, target)?;
    let Some((_, bytes)) = avatar(&batch)? else {
        return Ok(false);
    };
    let dest = destination(&batch)?;
    let tmp = format!(".avatar-{}", crate::http_console::random_hex::<12>()?);
    let mut out = new_file(&dest, &tmp)?;
    let result = out
        .write_all(&bytes)
        .and_then(|_| out.sync_all())
        .map_err(|_| "avatar_copy_failed")
        .and_then(|_| {
            renameat2(
                &dest,
                tmp.as_str(),
                &dest,
                "self-image",
                RenameFlags::RENAME_NOREPLACE,
            )
            .map_err(|e| {
                if e == Errno::EEXIST {
                    "avatar_already_exists"
                } else {
                    "avatar_publish_failed"
                }
            })
        });
    if let Err(reason) = result {
        let _ = unlinkat(&dest, tmp.as_str(), UnlinkatFlags::NoRemoveDir);
        return Err(reason.into());
    }
    Ok(true)
}
