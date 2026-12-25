//! The manifests are the complete address space. Never append user-provided
//! strings to a directory. Opening each component relative to its parent
//! descriptor rejects symlinks even when names change during a request.
use base64::{engine::general_purpose::STANDARD, Engine};
use nix::{
    fcntl::{open, openat, OFlag},
    sys::stat::Mode,
};
use serde_json::{json, Value};
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path, sync::OnceLock};

const PACKS: [(&str, &str); 3] = [
    (
        "gemini-neko",
        include_str!("../../../../../assets/stickers/gemini-neko/pack-meta.json"),
    ),
    (
        "hakimi",
        include_str!("../../../../../assets/stickers/hakimi/pack-meta.json"),
    ),
    (
        "gemini-flash",
        include_str!("../../../../../assets/stickers/gemini-flash/pack-meta.json"),
    ),
];
pub(super) fn enabled(basis: &Value) -> bool {
    let cfg = &basis["stickerConfig"];
    cfg["enabled"] == true && cfg["includeBuiltinStickers"] == true
}

pub(super) fn entries() -> &'static [Value] {
    static CATALOG: OnceLock<Vec<Value>> = OnceLock::new();
    CATALOG.get_or_init(||{
        let mut result=vec![];
        for (pack,raw) in PACKS{
            let Ok(meta)=serde_json::from_str::<Value>(raw)else{continue;};
            let Some(items)=meta["items"].as_object()else{continue;};
            for (file,item) in items{
                if file.contains(['/','\\']) || file.contains("..") || !(file.ends_with(".png")|| file.ends_with(".jpg")){continue;}
                let id=format!("local:{pack}/{file}");
                result.push(json!({"id":id,"resId":id,"desc":item["desc"],"tags":item["tags"],"usage":item["usage"],
                    "builtin":true,"localNote":"","md5":"","source":"builtin","useCount":0,"lastUsedAt":0}));
            }
        }
        result
    })
}

fn resolve(raw: &str) -> Option<&'static Value> {
    let query = raw.trim();
    if query.is_empty() || query.len() > 384 || query.contains("..") || query.contains('\\') {
        return None;
    }
    let mut matches = entries().iter().filter(|entry| {
        let id = entry["id"].as_str().unwrap();
        id == query
            || id.strip_prefix("local:") == Some(query)
            || id.rsplit('/').next() == Some(query)
    });
    let result = matches.next()?;
    matches.next().is_none().then_some(result)
}

fn read(entry: &Value) -> Option<(String, &'static str)> {
    let (pack, file) = entry["id"]
        .as_str()?
        .strip_prefix("local:")?
        .split_once('/')?;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
    let dirs = flags | OFlag::O_DIRECTORY;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    let mut dir = open(root, dirs, Mode::empty()).ok()?;
    for component in ["assets", "stickers", pack] {
        dir = openat(&dir, component, dirs, Mode::empty()).ok()?;
    }
    let file = File::from(openat(&dir, file, flags, Mode::empty()).ok()?);
    let meta = file.metadata().ok()?;
    const LIMIT: u64 = 1536 * 1024;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len() {
        return None;
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else {
        return None;
    };
    Some((STANDARD.encode(bytes), mime))
}

pub(crate) fn lookup(basis: &Value, id: &str) -> Option<Value> {
    if !enabled(basis) {
        return None;
    }
    let item = resolve(id)?;
    Some(json!({"id":item["id"],"desc":item["desc"]}))
}

pub(crate) fn segment(id: &str) -> Option<Value> {
    let (data, _) = read(resolve(id)?)?;
    Some(json!({"type":"image","data":{"file":format!("base64://{data}")}}))
}
pub(super) fn image(input: &Value, basis: &Value) -> Value {
    if !enabled(basis) {
        return json!({"ok":false,"error":"stickers_disabled"});
    }
    let Some(item) = input["stickerId"].as_str().and_then(resolve) else {
        return json!({"ok":false,"error":"sticker_not_found"});
    };
    let Some((data, mime)) = read(item) else {
        return json!({"ok":false,"error":"sticker_unavailable"});
    };
    json!({"ok":true,"sticker":{"id":item["id"],"desc":item["desc"]},"image":{"data":data,"mimeType":mime}})
}
