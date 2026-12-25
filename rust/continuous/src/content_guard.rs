//! Offline heuristic corresponding to src/sensitive.js. It returns a decision
//! only, never matched text. It neither knows credentials nor replaces the
//! caller's exact-match and authorization checks. Do not reject bare hashes.
use serde_json::Value;

fn space(c: char) -> bool {
    c != '\u{85}' && (c.is_whitespace() || c == '\u{feff}')
}

// Compatibility forms relevant to ASCII paths, separators and keyword names.
// This deliberately does not claim to implement full Unicode NFKC.
fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        let code = c as u32;
        let push = match c {
            '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => continue,
            '！'..='～' => char::from_u32(code - 0xfee0).unwrap(),
            'Ⓐ'..='Ⓩ' => (b'A' + (code - 0x24b6) as u8) as char,
            'ⓐ'..='ⓩ' => (b'a' + (code - 0x24d0) as u8) as char,
            '①'..='⑨' => (b'1' + (code - 0x2460) as u8) as char,
            '⓪' => '0',
            '\u{1d400}'..='\u{1d6a3}' => {
                let pos = ((code - 0x1d400) % 52) as u8;
                (if pos < 26 {
                    b'A' + pos
                } else {
                    b'a' + pos - 26
                }) as char
            }
            '\u{1d7ce}'..='\u{1d7ff}' => (b'0' + ((code - 0x1d7ce) % 10) as u8) as char,
            'K' => 'K',
            'ℯ' => 'e',
            'ℴ' => 'o',
            'ſ' => 's',
            '﹕' | '︓' => ':',
            '﹦' => '=',
            '﹨' => '\\',
            '﹒' | '․' => '.',
            '﹣' => '-',
            '﹍' | '﹎' | '﹏' | '︳' | '︴' => '_',
            _ => c,
        };
        out.push(push);
    }
    out
}

fn path_char(c: char) -> bool {
    !space(c) && !matches!(c, '"' | '\'' | '<' | '>' | '|')
}

fn path(s: &str, boundary: bool) -> bool {
    let bytes = s.as_bytes();
    if let Some(unc) = s.strip_prefix(r"\\") {
        let host = unc
            .chars()
            .take_while(|&c| c != '\\' && path_char(c))
            .map(char::len_utf8)
            .sum::<usize>();
        return host > 0
            && unc[host..]
                .strip_prefix('\\')
                .and_then(|p| p.chars().next())
                .is_some_and(path_char);
    }
    if !boundary {
        return false;
    }
    if bytes[0] == b'/' {
        return ["/home/", "/users/", "/etc/", "/var/", "/root/"]
            .iter()
            .any(|p| s.starts_with(p));
    }
    bytes[0].is_ascii_alphabetic()
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'))
        && s[3..].chars().next().is_some_and(path_char)
}

fn assignment(tail: &str) -> bool {
    let tail = tail.strip_prefix(['"', '\'']).unwrap_or(tail);
    let rest = tail.trim_start_matches(space);
    if let Some(value) = rest.strip_prefix([':', '=', '是', '为']) {
        let value = value.trim_start_matches(space);
        let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
        // The original JS regex counts UTF-16 units (no unicode flag).
        if value
            .chars()
            .take_while(|&c| !space(c) && !matches!(c, '，' | '。' | '；' | '、' | '"' | '\''))
            .take(3)
            .map(char::len_utf16)
            .sum::<usize>()
            >= 3
        {
            return true;
        }
    }
    rest.len() != tail.len()
        && rest.as_bytes().get(..3).is_some_and(|prefix| {
            prefix
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(b))
        })
}

fn matches_form(form: &str) -> bool {
    const KEYS: &[&str] = &[
        "token",
        "密码",
        "密钥",
        "口令",
        "password",
        "passwd",
        "secret",
        "apikey",
        "api_key",
        "api-key",
        "authorization",
        "bearer",
        "accesskey",
        "access_key",
        "access-key",
        "credential",
        "sessdata",
        "bilijct",
        "bili_jct",
        "bili-jct",
    ];
    let lower = form.to_ascii_lowercase();
    let mut boundary = true;
    for (i, c) in lower.char_indices() {
        let rest = &lower[i..];
        if path(rest, boundary)
            || (matches!(c, 't' | '密' | '口' | 'p' | 's' | 'a' | 'b' | 'c')
                && KEYS
                    .iter()
                    .any(|key| rest.strip_prefix(key).is_some_and(assignment)))
        {
            return true;
        }
        boundary = !c.is_ascii_alphanumeric();
    }
    false
}

fn digit(b: u8) -> Option<u8> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' | b'-' => 62,
        b'/' | b'_' => 63,
        _ => return None,
    })
}

// Only a single decoding pass. A legal unpadded length and zero residual
// bits are equivalent to re-encoding and comparing the normalized base64.
fn encoded(raw: &[u8]) -> bool {
    if raw.len() < 16 || raw.len() % 4 == 1 {
        return false;
    }
    let mut decoded = Vec::with_capacity(raw.len() / 4 * 3 + 2);
    let (mut bits, mut n) = (0u16, 0u8);
    for &b in raw {
        let Some(value) = digit(b) else {
            return false;
        };
        bits = (bits << 6) | u16::from(value);
        n += 6;
        if n >= 8 {
            n -= 8;
            decoded.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    bits == 0 && std::str::from_utf8(&decoded).is_ok_and(|s| check_forms(s, false))
}

fn check_forms(raw: &str, decode: bool) -> bool {
    let canonical = normalize(raw);
    let check = |s: &str| {
        matches_form(s) || (decode && s.as_bytes().split(|&b| digit(b).is_none()).any(encoded))
    };
    if check(&canonical) {
        return true;
    }
    let compact: String = canonical
        .chars()
        .filter(|&c| !space(c) && !matches!(c, '.' | '_' | '-'))
        .collect();
    compact != canonical && check(&compact)
}

pub(crate) fn sensitive(text: &str) -> bool {
    check_forms(text, true)
}

// Audit individual bubbles and the complete message, including split labels.
fn batch<'a>(messages: impl Iterator<Item = &'a str>) -> bool {
    let mut joined = String::new();
    let mut count = 0;
    for message in messages {
        if sensitive(message) {
            return true;
        }
        if count > 0 {
            joined.push('\n');
        }
        joined.push_str(message);
        count += 1;
    }
    count > 1 && sensitive(&joined)
}

pub(crate) fn blocked(messages: &Value) -> bool {
    match messages {
        Value::String(s) => sensitive(s),
        Value::Array(rows) => {
            rows.iter().any(|v| !v.is_string()) || batch(rows.iter().filter_map(Value::as_str))
        }
        _ => true,
    }
}

pub(crate) fn blocked_batch(messages: &[String]) -> bool {
    batch(messages.iter().map(String::as_str))
}
