//! Pure tts-engine.js / voice-core.js helpers. clean_text_for_tts takes a
//! UTF-16 budget (None = 180). parse_target_key returns {kind,id,key} or None.
//! Names and metadata are display values, never paths or authorization.
//! No filesystem access, synthesis, probing, subprocesses or delivery.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num_json};
use serde_json::{json, Value};

pub const AUDIO_EXTS: &[&str] = &[
    ".mp3", ".wav", ".ogg", ".oga", ".opus", ".m4a", ".aac", ".flac", ".amr", ".silk", ".slk",
    ".wma", ".spx",
];
pub const DEFAULT_MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const DEFAULT_MAX_SECONDS: u64 = 300;
pub const VOLUME_MIN: f64 = 0.1;
pub const VOLUME_MAX: f64 = 4.0;

fn space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

// JS slice can split a surrogate pair. Keep a valid UTF-8 prefix for native callers.
fn prefix(s: &str, mut units: usize) -> &str {
    for (i, c) in s.char_indices() {
        if c.len_utf16() > units {
            return &s[..i];
        }
        units -= c.len_utf16();
    }
    s
}

// Each pass runs on the preceding pass's output, in the original JS order.
fn code(mut s: &str, fence: &str) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some((before, rest)) = s.split_once(fence) {
        out.push_str(before);
        if fence == "`" && rest.starts_with('`') {
            out.push('`');
            s = rest;
            continue;
        }
        let Some((body, after)) = rest.split_once(fence) else {
            out.push_str(fence);
            s = rest;
            break;
        };
        out.push_str(if fence == "`" { body } else { " " });
        s = after;
    }
    out.push_str(s);
    out
}

fn links(mut s: &str, image: bool) -> String {
    let start = if image { "![" } else { "[" };
    let mut out = String::with_capacity(s.len());
    while let Some((before, rest)) = s.split_once(start) {
        let Some((label, end)) = rest.split_once(']') else {
            break;
        };
        out.push_str(before);
        if (image || !label.is_empty()) && end.starts_with('(') {
            if let Some((_, after)) = end.split_once(')') {
                out.push_str(if image { " " } else { label });
                s = after;
                continue;
            }
            // No later URL can end either.
            out.push_str(start);
            s = rest;
            break;
        }
        out.push_str(start);
        out.push_str(label);
        out.push(']');
        s = end;
    }
    out.push_str(s);
    out
}

fn without_urls(mut s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some(i) = s.find(['h', 'H']) {
        out.push_str(&s[..i]);
        s = &s[i..];
        let rest = ["https://", "http://"].into_iter().find_map(|p| {
            s.get(..p.len())
                .filter(|head| head.eq_ignore_ascii_case(p))
                .map(|_| &s[p.len()..])
        });
        if let Some(tail) = rest.filter(|t| t.starts_with(|c: char| !space(c))) {
            out.push(' ');
            s = tail.trim_start_matches(|c: char| !space(c));
        } else {
            out.push_str(&s[..1]);
            s = &s[1..];
        }
    }
    out.push_str(s);
    out
}

fn stage(mut s: &str, square: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let limit = if square { 24 } else { 30 };
    while let Some(i) = s.find(|c| {
        if square {
            c == '['
        } else {
            matches!(c, '（' | '(')
        }
    }) {
        out.push_str(&s[..i]);
        let open = s[i..].chars().next().unwrap();
        s = &s[i + open.len_utf8()..];
        let mut units = 0;
        let mut consumed = None;
        for (j, c) in s.char_indices() {
            let closes = if square {
                c == ']'
            } else {
                matches!(c, '）' | ')')
            };
            if closes {
                if units > 0 {
                    consumed = Some(j + c.len_utf8());
                }
                break;
            }
            units += c.len_utf16();
            if units > limit || matches!(c, '\r' | '\n') || (!square && c == '(') {
                break;
            }
        }
        if let Some(n) = consumed {
            out.push(' ');
            s = &s[n..];
        } else {
            out.push(open);
        }
    }
    out.push_str(s);
    out
}

pub fn fallback_text(raw: &str) -> String {
    prefix(
        &stage(raw, false)
            .split(space)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        220,
    )
    .to_owned()
}
pub fn clean_text_for_tts(raw: &str, max_chars: Option<f64>) -> String {
    if js_trim(raw).is_empty() {
        return String::new();
    }
    let s = code(&code(raw, "```"), "`");
    let s = without_urls(&links(&links(&s, true), false));
    let s = stage(&stage(&s, false), true);
    let mut out = String::new();
    let mut newline = false;
    let mut gap = false;
    for c in s.chars() {
        let line = matches!(c, '\r' | '\n');
        if line && newline {
            continue;
        }
        newline = line;
        if !line
            && (space(c)
                || matches!(c,'\u{1f300}'..='\u{1faff}'|'\u{2600}'..='\u{27bf}'|'*'|'_'|'~'|'>'|'#'))
        {
            gap = !out.is_empty();
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push(if line { '，' } else { c });
    }
    let limit = max_chars
        .filter(|v| !v.is_nan() && *v != 0.)
        .unwrap_or(180.)
        .clamp(20., 400.) as usize;
    js_trim(prefix(&out, limit)).to_owned()
}

fn basename(file: &str) -> &str {
    file.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

pub fn is_audio_file(file: &str) -> bool {
    let base = basename(file);
    base.rfind('.')
        .is_some_and(|i| i > 0 && AUDIO_EXTS.contains(&base[i..].to_lowercase().as_str()))
}

pub fn sanitize_upload_name(name: &str) -> String {
    let name = name.replace('\\', "/");
    let safe = basename(&name).replace(|c: char| c <= '\u{1f}' || "<>:\"|?*".contains(c), "_");
    let mut base = js_trim(safe.trim_start_matches('.')).to_owned();
    if base.is_empty() {
        base.push_str("audio");
    }
    if !is_audio_file(&base) {
        base.push_str(".mp3");
    }
    let ext = &base[base.rfind('.').unwrap()..];
    if base.encode_utf16().count() > 120 {
        return format!("{}{}", prefix(&base, 120 - ext.encode_utf16().count()), ext);
    }
    base
}

pub fn parse_target_key(key: &str) -> Option<Value> {
    let key = js_trim(key);
    let (kind, id) = key.split_once(':')?;
    if !matches!(kind, "group" | "private")
        || id.is_empty()
        || id.starts_with('0')
        || !id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(json!({"kind":kind,"id":id,"key":key}))
}

// toFixed chooses the larger magnitude for exact ties, unlike Rust formatting.
fn fixed(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return js_number(v);
    }
    let scale = 10f64.powi(digits as i32);
    let scaled = v.abs() * scale;
    if scaled.fract() == 0.5 && v.abs().mul_add(scale, -scaled) == 0. {
        return format!("{:.*}", digits, (scaled.ceil() / scale).copysign(v));
    }
    format!("{v:.digits$}")
}

fn js_number(v: f64) -> String {
    if v.is_infinite() {
        return if v.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into();
    }
    if v == 0. {
        return "0".into();
    }
    if v.abs() >= 1e21 || v.abs() < 1e-6 {
        let e = format!("{v:e}");
        return if e.contains("e-") {
            e
        } else {
            e.replace('e', "e+")
        };
    }
    v.to_string()
}

pub fn format_bytes(n: f64) -> String {
    let v = if n.is_nan() { 0. } else { n };
    if v < 1024. {
        format!("{} B", js_number(v))
    } else if v < 1048576. {
        format!("{} KB", fixed(v / 1024., 1))
    } else {
        format!("{} MB", fixed(v / 1048576., 2))
    }
}

pub fn format_duration(seconds: f64) -> String {
    let s = seconds.max(0.).round();
    let m = (s / 60.).floor();
    let r = js_number(s % 60.);
    if m > 0. {
        format!("{}分{r:0>2}秒", js_number(m))
    } else {
        format!("{r}秒")
    }
}

pub fn describe_audio(info: &Value) -> String {
    let mut parts = Vec::new();
    if js_truthy(&info["duration"]) {
        parts.push(format_duration(js_to_number(&info["duration"])));
    }
    if js_truthy(&info["size"]) {
        parts.push(format_bytes(js_to_number(&info["size"])));
    }
    if js_truthy(&info["codec"]) {
        parts.push(js_to_string(&info["codec"]));
    }
    if js_truthy(&info["sampleRate"]) {
        parts.push(format!(
            "{}kHz",
            fixed(js_to_number(&info["sampleRate"]) / 1000., 1)
        ));
    }
    if js_truthy(&info["channels"]) {
        parts.push(if info["channels"].as_f64() == Some(1.) {
            "单声道".to_owned()
        } else {
            format!("{}声道", js_to_string(&info["channels"]))
        });
    }
    if parts.is_empty() {
        "未知音频".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub fn resolve_audio_processing(options: &Value) -> Result<Value, &'static str> {
    if options["normalize"] == true {
        let loudness = &options["loudness"];
        let (key, target) = if let Some(n) = loudness.as_f64() {
            if !(-40. ..=-5.).contains(&n) {
                return Err("invalid_loudness");
            }
            (js_number(n), n)
        } else {
            let key = if loudness.is_null() {
                "normal".into()
            } else {
                js_to_string(loudness)
            };
            let target = match key.as_str() {
                "quiet" => -20.,
                "normal" => -16.,
                "loud" => -13.,
                _ => return Err("unknown_loudness"),
            };
            (key, target)
        };
        return Ok(json!({"volume":1,"loudness":num_json(target),"loudnessKey":key}));
    }
    let volume = options.get("volume").map_or(1., js_to_number);
    if !(VOLUME_MIN..=VOLUME_MAX).contains(&volume) {
        return Err("invalid_volume");
    }
    Ok(json!({"volume":num_json(volume),"loudness":null,"loudnessKey":null}))
}
