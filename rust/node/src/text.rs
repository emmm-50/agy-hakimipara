use hakimi_bm25::text;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;

fn decode_utf16le(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

#[napi]
pub fn split_for_qq_cuts(utf16le: Buffer, max: u32) -> Vec<u32> {
    let units = decode_utf16le(utf16le.as_ref());
    text::split_for_qq_cuts(&units, max as usize)
        .into_iter()
        .map(|cut| cut as u32)
        .collect()
}

#[napi]
pub fn truncate_text_cut(utf16le: Buffer, max: u32) -> u32 {
    let units = decode_utf16le(utf16le.as_ref());
    text::truncate_text_cut(&units, max as usize) as u32
}

#[napi]
pub fn truncate_text_tail_start(utf16le: Buffer, max: u32) -> u32 {
    let units = decode_utf16le(utf16le.as_ref());
    text::truncate_text_tail_start(&units, max as usize) as u32
}
