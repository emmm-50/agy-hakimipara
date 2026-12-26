//! Bounded header checks for incoming and generated media. No native decoder
//! is invoked on an untrusted buffer.
use super::{Result, LIMIT};
type Dimensions = (u32, u32);
fn png(bytes: &[u8]) -> Option<Dimensions> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    if !matches!(bytes.get(24)?, 1 | 2 | 4 | 8 | 16)
        || !matches!(bytes.get(25)?, 0 | 2 | 3 | 4 | 6)
        || bytes.get(26..28)? != [0, 0]
        || *bytes.get(28)? > 1
    {
        return None;
    }
    let mut tail = bytes.get(33..)?;
    let mut data = false;
    for _ in 0..4096 {
        let len = u32::from_be_bytes(tail.get(..4)?.try_into().ok()?) as usize;
        let kind = tail.get(4..8)?;
        if len > tail.len() {
            return None;
        }
        match kind {
            b"IHDR" => return None,
            b"IEND" => return (data && tail == b"\0\0\0\0IEND\xaeB\x60\x82").then_some((w, h)),
            b"IDAT" => data |= len > 0,
            _ => (),
        }
        tail = tail.get(12 + len..)?;
    }
    None
}
fn jpeg(bytes: &[u8]) -> Option<Dimensions> {
    let mut tail = bytes.strip_prefix(b"\xff\xd8")?.strip_suffix(b"\xff\xd9")?;
    let mut size = None;
    for _ in 0..512 {
        if tail.first() != Some(&0xff) {
            return None;
        }
        while tail.first() == Some(&0xff) {
            tail = &tail[1..];
        }
        let tag = *tail.first()?;
        let len = u16::from_be_bytes(tail.get(1..3)?.try_into().ok()?) as usize;
        let segment = tail.get(3..1 + len)?;
        tail = tail.get(1 + len..)?;
        match tag {
            0xc0..=0xcf if !matches!(tag, 0xc4 | 0xc8 | 0xcc) => {
                let h = u16::from_be_bytes(segment.get(1..3)?.try_into().ok()?);
                let w = u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?);
                if size.is_some() {
                    return None;
                }
                size = Some((w.into(), h.into()));
            }
            0xda if !tail.is_empty() => return size,
            _ => (),
        }
    }
    None
}
fn webp(bytes: &[u8]) -> Option<Dimensions> {
    if bytes.get(8..12)? != b"WEBP"
        || u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize != bytes.len() - 8
    {
        return None;
    }
    let data = bytes.get(20..)?;
    match bytes.get(12..16)? {
        b"VP8X" if data.len() >= 10 => {
            let dim = |i: usize| 1 + u32::from_le_bytes([data[i], data[i + 1], data[i + 2], 0]);
            Some((dim(4), dim(7)))
        }
        b"VP8L" if data.first() == Some(&0x2f) => {
            let bits = u32::from_le_bytes(data.get(1..5)?.try_into().ok()?);
            Some((1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff)))
        }
        b"VP8 " if data.len() >= 10 && &data[3..6] == b"\x9d\x01\x2a" => {
            let dim = |i: usize| u32::from(u16::from_le_bytes([data[i], data[i + 1]]) & 0x3fff);
            Some((dim(6), dim(8)))
        }
        _ => None,
    }
}

pub(crate) fn mime(bytes: &[u8]) -> Result<&'static str> {
    if !(24..=LIMIT).contains(&(bytes.len() as u64)) {
        return Err("invalid_image_size");
    }
    let (kind, size) = match &bytes[..4] {
        b"\x89PNG" => ("image/png", png(bytes)),
        [0xff, 0xd8, 0xff, _] => ("image/jpeg", jpeg(bytes)),
        b"RIFF" => ("image/webp", webp(bytes)),
        b"GIF8" if matches!(&bytes[4..6], b"7a" | b"9a") && bytes.ends_with(b";") => {
            let dim = |i: usize| u32::from(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
            ("image/gif", Some((dim(6), dim(8))))
        }
        _ => return Err("invalid_image_format"),
    };
    let (w, h) = size.ok_or("invalid_image_dimensions")?;
    if !(1..=64_000_000).contains(&w.saturating_mul(h)) {
        return Err("invalid_image_dimensions");
    }
    Ok(kind)
}
