//! Isolated audio preparation. Only the host owns delivery and receipts.
mod audio;
mod config;
mod system;
mod tts;
use audio::read_audio;
pub(crate) use audio::{incoming, Job};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
pub(crate) use config::{config, normalize};
use hakimi_continuous::voice_text::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
pub(crate) use system::system_worker;

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}
fn check(cancel: &dyn Fn() -> bool) -> Result<(), String> {
    if cancel() {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}
fn limits(v: &Value) -> Value {
    let n = |key: &str, default: u64| v[key].as_u64().unwrap_or(default);
    let positive = |key: &str, default: u64| match n(key, default) {
        0 => default,
        x => x,
    };
    json!({"maxBytes":positive("maxBytes",DEFAULT_MAX_BYTES).min(64*1024*1024),
 "maxSeconds":positive("maxSeconds",DEFAULT_MAX_SECONDS),
 "maxPerMinute":n("maxPerMinute",2),"maxPerHour":n("maxPerHour",10)})
}

fn library(root: &Path, voice: &Value) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|_| "语音工作目录不可用")?;
    let dir = match s(&voice["dir"]) {
        "" => "audio",
        v => v,
    };
    let path = Path::new(dir);
    if !path.starts_with("audio")
        || path
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err("隔离语音库只能位于 audio 目录下".into());
    }
    let mut base = root.to_owned();
    for part in path.components() {
        base.push(part);
        if base.is_symlink() {
            return Err("语音库不能使用符号链接".into());
        }
    }
    Ok(base)
}
fn walk(
    dir: &Path,
    base: &Path,
    depth: usize,
    out: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("无法打开语音库".into()),
    };
    for e in entries.flatten() {
        check(cancel)?;
        if e.file_name().as_encoded_bytes().first() == Some(&b'.') {
            continue;
        }
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth < 4 {
            walk(&e.path(), base, depth + 1, out, cancel)?
        } else if kind.is_file() {
            let path = e.path();
            if let Some(name) = path
                .strip_prefix(base)
                .ok()
                .and_then(Path::to_str)
                .filter(|s| is_audio_file(s))
            {
                out.push(name.into())
            }
        }
    }
    Ok(())
}

// Operator paths are resolved relative to the isolated library, never cwd
// or HOME. File URLs are decoded before applying the same descriptor walk.
fn library_name(dir: &Path, raw: &str, manual: bool) -> Result<(String, &'static str), String> {
    let via = if manual {
        "voice-dir"
    } else {
        "voice-dir-safe"
    };
    let mut raw = raw.replace('\\', "/");
    let uri = manual
        && raw
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("file://"));
    if uri {
        let mut bytes = raw[7..].bytes();
        let mut decoded = Vec::new();
        while let Some(c) = bytes.next() {
            if c != b'%' {
                decoded.push(c);
                continue;
            }
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|v| (v as char).to_digit(16))
                    .ok_or("无效文件地址")
            };
            decoded.push((digit()? * 16 + digit()?) as u8)
        }
        raw = String::from_utf8(decoded).map_err(|_| "无效文件地址")?;
        if !raw.starts_with('/') {
            return Err("仅允许本地语音库文件".into());
        }
    }
    if manual && Path::new(&raw).is_absolute() {
        let rel = Path::new(&raw)
            .strip_prefix(dir)
            .map_err(|_| "只允许语音库内的文件")?;
        return Ok((
            rel.to_string_lossy().into_owned(),
            if uri { "file-url" } else { "absolute" },
        ));
    }
    Ok((raw.strip_prefix("./").unwrap_or(&raw).to_owned(), via))
}

fn copy_input(
    job: &Job,
    dir: &Path,
    name: &str,
    limits: &Value,
) -> Result<(PathBuf, String), String> {
    let source = Path::new(name);
    if name.is_empty()
        || name.contains(['\\', ':', '\0'])
        || source
            .components()
            .any(|p| !matches!(p, Component::Normal(v) if !v.as_encoded_bytes().starts_with(b".")))
    {
        return Err("只允许语音库中的相对文件名".into());
    }
    // Resolve from the trusted job root via descriptors, including implicit
    // extension lookups. A renamed directory must not redirect an open.
    use nix::{
        fcntl::{open, openat, OFlag},
        sys::stat::Mode,
    };
    let root = job.0.parent().ok_or("语音工作目录不可用")?;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
    let dirs = flags | OFlag::O_DIRECTORY;
    let mut parent = open(root, dirs, Mode::empty()).map_err(|_| "语音工作目录不可用")?;
    let relative = dir.strip_prefix(root).map_err(|_| "语音库目录无效")?;
    for part in relative
        .components()
        .chain(source.parent().unwrap_or(Path::new("")).components())
    {
        let Component::Normal(component) = part else {
            return Err("语音库目录无效".into());
        };
        parent = openat(&parent, component, dirs, Mode::empty()).map_err(|_| "语音库目录不可用")?;
    }
    let leaf = source
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("文件名无效")?;
    let suffixes: &[&str] = if source.extension().is_none() {
        AUDIO_EXTS
    } else if is_audio_file(name) {
        &[""]
    } else {
        return Err("不支持的音频格式".into());
    };
    let (file, name) = suffixes
        .iter()
        .find_map(|ext| {
            let candidate = format!("{leaf}{ext}");
            openat(&parent, candidate.as_str(), flags, Mode::empty())
                .ok()
                .map(|fd| (fs::File::from(fd), format!("{name}{ext}")))
        })
        .ok_or("语音库中没有此文件")?;
    let ext = name.rsplit('.').next().unwrap().to_ascii_lowercase();
    let dest = job.0.join(format!("input.{ext}"));
    fs::write(
        &dest,
        audio::read_file(file, limits["maxBytes"].as_u64().unwrap())?,
    )
    .map_err(|_| "复制语音失败")?;
    Ok((dest, name))
}

pub(crate) fn list(
    root: &Path,
    voice: &Value,
    body: &Value,
    agent: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<Value, String> {
    check(cancel)?;
    if agent && voice["enabled"] != true {
        return Err("语音功能已关闭".into());
    }
    let dir = library(root, voice)?;
    let limits = limits(voice);
    let mut names = Vec::<String>::new();
    walk(&dir, &dir, 0, &mut names, cancel)?;
    names.sort();
    let mut items = Vec::new();
    for name in names.into_iter().take(100) {
        check(cancel)?;
        let mut item = json!({"name":name});
        if !matches!(&body["probe"], Value::Bool(false))
            && body["probe"] != "0"
            && body["probe"] != 0
        {
            let job = Job::new(root)?;
            match copy_input(&job, &dir, &name, &limits)
                .and_then(|(path, _)| audio::probe(&job, &path, &limits, cancel))
            {
                Ok(info) => {
                    item = json!({"name":name,"ok":true,"bytes":info["size"],"seconds":info["duration"],"detail":info["detail"]})
                }
                Err(e) => {
                    check(cancel)?;
                    item = json!({"name":name,"ok":false,"error":e,"seconds":null,"detail":null})
                }
            }
        }
        items.push(item);
    }
    let hint = if items.is_empty() {
        "语音库为空，请先将音频放入语音库"
    } else {
        "用 qq_send_voice 传 name 即可把其中一个当语音发出去"
    };
    let mut out = json!({"ok":true,"key":body["key"],"voices":items,"count":items.len(),"limits":limits,"hint":hint});
    if !agent {
        out["dir"] = dir.to_string_lossy().into_owned().into()
    }
    Ok(out)
}

pub(crate) fn prepare(
    root: &Path,
    voice: &Value,
    body: &Value,
    op: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<Value, String> {
    check(cancel)?;
    let limits = limits(voice);
    let job;
    let (path, mut data) = match op {
        "preview" | "speak" => {
            let prev = normalize(&voice["tts"], &Value::Null);
            let cfg = if op == "preview" {
                normalize(&body["config"], &prev)
            } else {
                prev
            };
            if op == "speak" && cfg["enabled"] != true {
                return Err("AI 语音合成（TTS）尚未启用".into());
            }
            let text = match s(&body["text"]) {
                "" if op == "preview" => "主人好呀，这是一条测试语音，听起来自然吗？",
                v => v,
            };
            let clean = tts::audited_text(voice, &cfg, text)?;
            job = Job::new(root)?;
            tts::synth(&job, voice, &cfg, clean, cancel)?
        }
        "sendVoice" | "manual" => {
            if op == "sendVoice" && voice["enabled"] != true {
                return Err("语音功能已关闭".into());
            }
            let name = if op == "manual" {
                body.get("file")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&body["path"])
            } else {
                body.get("voice")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&body["file"])
            };
            job = Job::new(root)?;
            let dir = library(root, voice)?;
            let (name, via) = library_name(&dir, s(name), op == "manual")?;
            let (path, file) = copy_input(&job, &dir, &name, &limits)?;
            let via = if file == name {
                via.to_owned()
            } else {
                format!("{via}+ext")
            };
            let file = if op == "manual" {
                file
            } else {
                file.rsplit('/').next().unwrap().to_owned()
            };
            (
                path,
                json!({"file":file,"via":via,"limits":limits,"readback":null}),
            )
        }
        _ => return Err("unknown_voice_operation".into()),
    };
    let dry = body["dryRun"] == true && op != "preview";
    let mut options = json!({});
    if op != "preview" {
        let audio = if op == "speak" { &Value::Null } else { body };
        let vol = audio
            .get("volume")
            .filter(|v| !v.is_null())
            .unwrap_or(&voice["defaultVolume"]);
        if !vol.is_null() {
            options["volume"] = vol.clone()
        }
        options["normalize"] = audio["normalize"].clone();
        options["loudness"] = audio
            .get("loudness")
            .filter(|v| !v.is_null())
            .unwrap_or(&voice["loudness"])
            .clone();
    }
    let plan = resolve_audio_processing(&options)?;
    let (out, info) = if dry {
        (path.clone(), audio::probe(&job, &path, &limits, cancel)?)
    } else {
        audio::process(&job, &path, &plan, &limits, cancel)?
    };
    check(cancel)?;
    data.as_object_mut()
        .unwrap()
        .extend(info.as_object().unwrap().clone());
    if op != "preview" {
        data["volume"] = plan["volume"].clone();
        data["loudness"] = plan["loudness"].clone();
    }
    data["ok"] = true.into();
    data["key"] = body["key"].clone();
    if dry {
        data["dryRun"] = true.into();
        data["limits"] = limits;
        return Ok(data);
    }
    let bytes = read_audio(&out, limits["maxBytes"].as_u64().unwrap())?;
    if op == "preview" {
        data["audioBase64"] = B64.encode(bytes).into()
    } else {
        let mut encoded = "base64://".to_owned();
        B64.encode_string(bytes, &mut encoded);
        data.as_object_mut().unwrap().remove("mimeType");
        data["segment"] = json!({"type":"record","data":{"file":encoded}})
    }
    check(cancel)?;
    Ok(data)
}
