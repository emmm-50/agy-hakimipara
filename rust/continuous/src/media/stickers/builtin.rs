//! Built-in stickers are embedded from the shipped manifests at build time.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::sync::OnceLock;
include!(concat!(env!("OUT_DIR"), "/stickers.rs"));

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
                if bundled(&format!("local:{pack}/{file}")).is_none() || file.contains(['/','\\']) || file.contains("..") || !(file.ends_with(".png")|| file.ends_with(".jpg")){continue;}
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
    let bytes = bundled(entry["id"].as_str()?)?;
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
