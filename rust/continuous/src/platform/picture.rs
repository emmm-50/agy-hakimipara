//! Envelope checks only. Never open a filename or URL. Restrict inline
//! images to small static PNG and JPEG packets without text/EXIF metadata.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

fn size(w: u32, h: u32) -> bool {
    (1..=4096).contains(&w) && (1..=4096).contains(&h) && w * h <= 4_194_304
}

fn png(bytes: &[u8]) -> Option<()> {
    let mut tail = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut pixels = false;
    for i in 0..256 {
        let len = u32::from_be_bytes(tail.get(..4)?.try_into().ok()?) as usize;
        if len > bytes.len() {
            return None;
        }
        let payload = tail.get(8..8 + len)?;
        let kind = tail.get(4..8)?;
        tail = tail.get(12 + len..)?;
        if i == 0 {
            if kind != b"IHDR"
                || len != 13
                || !size(
                    u32::from_be_bytes(payload[..4].try_into().ok()?),
                    u32::from_be_bytes(payload[4..8].try_into().ok()?),
                )
                || !matches!(payload[8], 1 | 2 | 4 | 8 | 16)
                || !matches!(payload[9], 0 | 2 | 3 | 4 | 6)
                || payload[10] != 0
                || payload[11] != 0
                || payload[12] > 1
            {
                return None;
            }
            continue;
        }
        match kind {
            b"PLTE" | b"tRNS" | b"gAMA" | b"sRGB" | b"pHYs" | b"cHRM" => (),
            b"IDAT" => pixels |= len > 0,
            b"IEND" => return (pixels && len == 0 && tail.is_empty()).then_some(()),
            _ => return None,
        }
    }
    None
}

fn jpeg(bytes: &[u8]) -> Option<()> {
    let mut tail = bytes
        .strip_prefix(&[0xff, 0xd8])?
        .strip_suffix(&[0xff, 0xd9])?;
    let mut dimensions = false;
    for _ in 0..128 {
        if tail.first() != Some(&0xff) {
            return None;
        }
        let tag = *tail.get(1)?;
        let len = u16::from_be_bytes(tail.get(2..4)?.try_into().ok()?) as usize;
        let segment = tail.get(4..2 + len)?;
        tail = tail.get(2 + len..)?;
        match tag {
            0xc0 | 0xc2 if !dimensions && segment.len() >= 6 && segment[0] == 8 => {
                let h = u16::from_be_bytes([segment[1], segment[2]]);
                let w = u16::from_be_bytes([segment[3], segment[4]]);
                dimensions = size(w.into(), h.into());
                if !dimensions {
                    return None;
                }
            }
            0xdb | 0xc4 | 0xdd => (),
            0xe0 if segment.starts_with(b"JFIF\0") && segment.len() == 14 => (),
            0xda if dimensions && !segment.is_empty() && !tail.is_empty() => return Some(()),
            _ => return None,
        }
    }
    None
}

pub(super) fn extract(data: &Value, index: usize, sticker: bool) -> Option<Value> {
    let s = data["base64"]
        .as_str()
        .or_else(|| data["file"].as_str()?.strip_prefix("base64://"))?;
    let s = s.strip_prefix("base64://").unwrap_or(s);
    let (claimed, s) = if let Some(s) = s.strip_prefix("data:") {
        let (mime, b64) = s.split_once(";base64,")?;
        (Some(mime), b64)
    } else {
        (None, s)
    };
    if s.is_empty() || s.len() > 1024 * 1024 {
        return None;
    }
    let bytes = STANDARD.decode(s).ok()?;
    let mime = if png(&bytes).is_some() {
        "image/png"
    } else {
        jpeg(&bytes)?;
        "image/jpeg"
    };
    if claimed.is_some_and(|v| v != mime) {
        return None;
    }
    Some(json!({"index":index,"kind":if sticker{"sticker"}else{"image"},"mimeType":mime,"data":s}))
}
