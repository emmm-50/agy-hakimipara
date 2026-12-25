//! Markdown passes in the same order as src/md-to-plain.js.
use crate::js::js_trim;

fn space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

fn newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

// A successful match writes its replacement and returns the remaining input.
// On failure, advance one ASCII delimiter, leaving overlapping matches possible.
fn replace<'a>(
    mut s: &'a str,
    marker: &str,
    accept: impl Fn(&'a str, &mut String) -> Option<&'a str>,
) -> String {
    let mut out = String::with_capacity(s.len());
    while let Some(i) = s.find(marker) {
        out.push_str(&s[..i]);
        s = &s[i..];
        if let Some(rest) = accept(&s[marker.len()..], &mut out) {
            s = rest;
        } else {
            out.push_str(&s[..1]);
            s = &s[1..];
        }
    }
    out.push_str(s);
    out
}

fn unmark(s: &str, marker: &str) -> String {
    let delimiter = marker.as_bytes()[0] as char;
    replace(s, marker, |after, out| {
        let end = after.find(delimiter)?;
        let body = &after[..end];
        let rest = after[end..].strip_prefix(marker)?;
        if body.is_empty()
            || (matches!(marker, "`" | "*") && body.contains('\n'))
            || (marker == "*" && js_trim(body) != body)
        {
            return None;
        }
        out.push_str(body);
        Some(rest)
    })
}

// The JS regex bounds are in UTF-16 units. Never scan a whole unmatched suffix.
fn bounded_field(s: &str, limit: usize, stop: impl Fn(char) -> bool) -> Option<(&str, &str)> {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if stop(c) {
            return Some(s.split_at(i));
        }
        units += c.len_utf16();
        if units > limit {
            break;
        }
    }
    None
}

fn links(s: &str, image: bool) -> String {
    replace(s, if image { "![" } else { "[" }, |after, out| {
        let (label, tail) = bounded_field(after, 500, |c| c == ']' || c == '\n')?;
        let (url, tail) = bounded_field(tail.strip_prefix("](")?, 2000, |c| c == ')' || space(c))?;
        let rest = tail.strip_prefix(')')?;
        if url.is_empty() || (!image && label.is_empty()) {
            return None;
        }
        out.push_str(if label.is_empty() { url } else { label });
        if !image {
            out.push_str(" (");
            out.push_str(url);
            out.push(')');
        }
        Some(rest)
    })
}

// JS /^.../gm can consume whitespace across lines. After a match the next
// position is a line start only when the last consumed character was a break.
fn prefixes<'a>(
    mut s: &'a str,
    skip_space: bool,
    accept: impl Fn(&'a str, &mut String) -> Option<&'a str>,
) -> String {
    let mut out = String::with_capacity(s.len());
    while !s.is_empty() {
        let candidate = if skip_space {
            s.trim_start_matches(space)
        } else {
            s
        };
        if let Some(rest) = accept(candidate, &mut out) {
            let consumed = &s[..s.len() - rest.len()];
            s = rest;
            if consumed.ends_with(newline) {
                continue;
            }
        } else {
            out.push_str(&s[..s.len() - candidate.len()]);
            s = candidate;
        }
        let Some(i) = s.find(newline) else { break };
        let end = i + s[i..].chars().next().unwrap().len_utf8();
        out.push_str(&s[..end]);
        s = &s[end..];
    }
    out.push_str(s);
    out
}

fn required_space(s: &str) -> Option<&str> {
    s.starts_with(space).then(|| s.trim_start_matches(space))
}

pub(crate) fn md_to_plain(md: &str) -> String {
    let mut s = replace(md, "```", |after, out| {
        let (body, rest) = after.split_once("```")?;
        let body =
            body.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "_+-".contains(c));
        out.push_str(
            body.strip_prefix('\n')
                .unwrap_or(body)
                .trim_end_matches('\n'),
        );
        Some(rest)
    });
    s = unmark(&s, "`");
    if s.contains("](") {
        s = links(&s, true);
        s = links(&s, false);
    }
    for marker in ["***", "**", "*", "~~", "__"] {
        if s.contains(marker) {
            s = unmark(&s, marker);
        }
    }
    s = prefixes(&s, false, |line, _| {
        let tail = line.trim_start_matches('#');
        (1..=6)
            .contains(&(line.len() - tail.len()))
            .then(|| required_space(tail))?
    });
    s = prefixes(&s, false, |line, _| {
        let tail = line.strip_prefix('>')?;
        Some(tail.strip_prefix(space).unwrap_or(tail))
    });
    s = prefixes(&s, true, |line, out| {
        let rest = required_space(line.strip_prefix(['-', '*', '+'])?)?;
        out.push_str("• ");
        Some(rest)
    });
    s = prefixes(&s, true, |line, out| {
        let tail = line.trim_start_matches(|c: char| c.is_ascii_digit());
        if line.len() == tail.len() {
            return None;
        }
        let rest = required_space(tail.strip_prefix('.')?)?;
        out.push_str(&line[..line.len() - tail.len() + 1]);
        out.push(' ');
        Some(rest)
    });
    if s.contains('|') {
        s = s
            .split('\n')
            .filter(|line| {
                !line.contains('|') || !line.chars().all(|c| space(c) || ":|-".contains(c))
            })
            .collect::<Vec<_>>()
            .join("\n");
        s = prefixes(&s, true, |line, _| line.strip_prefix('|'));
        s = replace(&s, "|", |after, _| {
            let tail = after.trim_start_matches(space);
            if tail.is_empty() {
                return Some(tail);
            }
            let i = after[..after.len() - tail.len()].rfind(newline)?;
            Some(&after[i..])
        });
    }
    s = replace(&s, "\n\n\n", |after, out| {
        out.push_str("\n\n");
        Some(after.trim_start_matches('\n'))
    });
    js_trim(&s).to_owned()
}
