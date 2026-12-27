//! Image bytes stay in the delivery worker. No log, path, prompt or generated
//! base64 belongs in the public delivery receipt or session history.
mod assets;
mod format;
pub(crate) use format::mime;
mod process;
pub(crate) mod refs;
pub(crate) use assets::{avatar, local};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: u64 = 8 * 1024 * 1024;

pub(crate) fn packet(bytes: &[u8]) -> Value {
    let mut file = String::from("base64://");
    STANDARD.encode_string(bytes, &mut file);
    json!({"file":file,"bytes":bytes.len()})
}

fn decode(image: &Value) -> Result<Vec<u8>> {
    let data = image["data"]
        .as_str()
        .filter(|s| s.len() <= LIMIT.div_ceil(3) as usize * 4)
        .ok_or("invalid_image_payload")?;
    let bytes = STANDARD.decode(data).map_err(|_| "invalid_image_payload")?;
    if image["mimeType"] != mime(&bytes)? {
        return Err("image_type_mismatch");
    }
    Ok(bytes)
}

pub(crate) fn generate(
    root: &Path,
    cfg: &Value,
    body: &Value,
    references: &[Value],
    cancelled: &dyn Fn() -> bool,
) -> Result<Value> {
    use hakimi_continuous::image_request;
    if cfg["enabled"] != true {
        return Err("imagegen_disabled");
    }
    let request = image_request::prepare(body["key"].as_str().unwrap_or_default(), body)?;
    let requested = request["referenceMessageIds"]
        .as_array()
        .map_or(0, Vec::len);
    if references.len() > 3
        || references.len() > requested * 2
        || requested > 0 && references.is_empty()
    {
        return Err("invalid_image_references");
    }
    let binary = cfg["codexBin"]
        .as_str()
        .map(Path::new)
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or("invalid_codex_binary")?;
    let started = Instant::now();
    let timeout = Duration::from_millis(
        cfg["timeoutMs"]
            .as_u64()
            .unwrap_or(image_request::TIMEOUT_MS)
            .clamp(100, image_request::TIMEOUT_MS),
    );
    let check = || {
        if cancelled() {
            Err("imagegen_cancelled")
        } else if started.elapsed() >= timeout {
            Err("imagegen_timeout")
        } else {
            Ok(())
        }
    };
    check()?;
    let bytes = process::run(root, binary, &request, references, &check)?;
    check()?;
    let mut value = packet(&bytes);
    value["referenceCount"] = references.len().into();
    value["elapsedMs"] = (started.elapsed().as_millis() as u64).into();
    Ok(value)
}
