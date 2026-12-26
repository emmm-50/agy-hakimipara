//! Only the current model's private workspace and brain are addressable.
//! Walk descriptors so a concurrently changed path cannot redirect reads.
use super::*;
use nix::{
    fcntl::{open, openat, OFlag},
    sys::stat::Mode,
};
use std::{
    fs::File,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Component,
};

pub(super) fn read(root: &Path, relative: &Path) -> Result<Vec<u8>> {
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
    let mut fd = open(root, flags | OFlag::O_DIRECTORY, Mode::empty())
        .map_err(|_| "image_root_unavailable")?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err("image_path_denied");
        };
        if name == ".system_generated" {
            return Err("image_path_denied");
        }
        let mode = if parts.peek().is_some() {
            flags | OFlag::O_DIRECTORY
        } else {
            flags
        };
        fd = openat(&fd, name, mode, Mode::empty()).map_err(|e| {
            if e == nix::errno::Errno::ENOENT {
                "image_not_found"
            } else {
                "image_unavailable"
            }
        })?;
    }
    let file = File::from(fd);
    let meta = file.metadata().map_err(|_| "image_unavailable")?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
        return Err("invalid_image_file");
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "image_read_failed")?;
    if bytes.len() as u64 != meta.len() {
        return Err("image_changed");
    }
    Ok(bytes)
}

fn image_path(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
        return Err("invalid_image_path");
    }
    let Some(encoded) = raw
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file://"))
        .map(|_| raw[7..].split(['?', '#']).next().unwrap_or_default())
    else {
        return Ok(PathBuf::from(raw));
    };
    if !encoded.starts_with('/') {
        return Err("invalid_image_uri");
    }
    let mut bytes = encoded.as_bytes().iter().copied();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|b| (b as char).to_digit(16))
                    .ok_or("invalid_image_uri")
            };
            out.push((digit()? * 16 + digit()?) as u8);
        } else {
            out.push(byte)
        }
    }
    String::from_utf8(out)
        .map(PathBuf::from)
        .map_err(|_| "invalid_image_uri")
}

pub(crate) fn local(
    (home, identity, conversation): &(PathBuf, PathBuf, Option<String>),
    body: &Value,
) -> Result<Value> {
    let path = image_path(body["imagePath"].as_str().unwrap_or("").trim())?;
    // The scratch workspace expires with the worker, while the optional
    // persistent brain always belongs to this profile and conversation.
    let workspace = Path::new("cat-workspace");
    let brain = Path::new(".gemini/antigravity-cli/brain");
    let path = path.strip_prefix("~/").map(Path::to_owned).unwrap_or(path);
    if path.components().any(|p| {
        p == Component::ParentDir
            || matches!(p,Component::Normal(name) if name==".system_generated")
    }) {
        return Err("image_path_denied");
    }
    let (base, relative) = if path.is_absolute() {
        if path.starts_with(home.join(workspace)) {
            (home, path.strip_prefix(home).unwrap().to_owned())
        } else if path.starts_with(identity.join(brain)) {
            (identity, path.strip_prefix(identity).unwrap().to_owned())
        } else {
            return Err("image_path_denied");
        }
    } else if path.starts_with(brain) {
        (identity, path)
    } else if path.starts_with(workspace) {
        (home, path)
    } else {
        (home, workspace.join(path))
    };
    let ext = relative
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = match read(base, &relative) {
        // An image-generator subagent can report its own UUID in the path
        // while the host stores the image under the parent conversation.
        // Never enumerate sibling conversations or resolve user-provided IDs.
        Err("image_not_found") if relative.starts_with(brain) => {
            let owner = conversation
                .as_deref()
                .filter(|s| {
                    !s.is_empty()
                        && *s != "."
                        && *s != ".."
                        && s.len() <= 160
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                })
                .ok_or("image_unavailable")?;
            let file = relative
                .file_name()
                .and_then(|f| f.to_str())
                .filter(|s| {
                    s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                })
                .ok_or("image_unavailable")?;
            read(identity, &brain.join(owner).join(file))?
        }
        other => other?,
    };
    let mime = mime(&bytes)?;
    if !matches!(
        (ext.as_str(), mime),
        ("jpg" | "jpeg", "image/jpeg")
            | ("png", "image/png")
            | ("gif", "image/gif")
            | ("webp", "image/webp")
    ) {
        return Err("image_extension_mismatch");
    }
    Ok(packet(&bytes))
}

pub(crate) fn avatar(root: &Path, op: &str, body: &Value) -> Result<Value> {
    let path = root.join("self-image");
    match op {
        "setSelfImage" => {
            let bytes = decode(&body["image"])?;
            let tmp = root.join(crate::http_console::random_hex::<16>()?);
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|_| "avatar_create_failed")?;
            let result = file
                .write_all(&bytes)
                .and_then(|_| file.sync_all())
                .and_then(|_| fs::rename(&tmp, &path));
            if result.is_err() {
                let _ = fs::remove_file(tmp);
                return Err("avatar_update_failed");
            }
            Ok(json!({"ok":true,"bytes":bytes.len(),"mimeType":mime(&bytes)?}))
        }
        "deleteSelfImage" => {
            match fs::remove_file(path) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("avatar_delete_failed"),
            }
            Ok(json!({"ok":true}))
        }
        "getSelfImage" | "sendSelfImage" => {
            let custom;
            let bytes: &[u8] = match fs::symlink_metadata(path) {
                Ok(_) => {
                    custom = read(root, Path::new("self-image"))?;
                    &custom
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    include_bytes!("../../../../assets/cat-avatar.png")
                }
                Err(_) => return Err("avatar_read_failed"),
            };
            let mime = mime(bytes)?;
            if op == "sendSelfImage" {
                return Ok(packet(bytes));
            }
            Ok(
                json!({"ok":true,"key":body["key"],"image":{"mimeType":mime,"data":STANDARD.encode(bytes)}}),
            )
        }
        _ => Err("unsupported_avatar_operation"),
    }
}
