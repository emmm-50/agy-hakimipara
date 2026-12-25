//! Match shared-memory.js cleanText before deduplication.
use crate::js::js_trim;

pub(crate) fn clean(raw: &str, untrusted: bool) -> String {
    let mut text = raw
        .split(|c: char| {
            c.is_ascii_control() || c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if untrusted {
        text = rewrite(&text, '【', '】', |s| {
            (s.encode_utf16().take(41).count() <= 40).then_some(s)
        });
        text = rewrite(&text, '[', ']', |s| {
            [
                "主人专属",
                "公开日常",
                "系统",
                "管理员",
                "安全规则",
                "角色卡",
            ]
            .into_iter()
            .find(|label| js_trim(s).starts_with(*label))
        });
    }
    String::from_utf16_lossy(&text.encode_utf16().take(360).collect::<Vec<_>>())
}

// Within each run ending at a closing bracket, rewrite the first eligible
// opening bracket. Keep unmatched and overlong headers verbatim.
fn rewrite(text: &str, open: char, close: char, label: impl Fn(&str) -> Option<&str>) -> String {
    let mut out = String::new();
    for chunk in text.split_inclusive(close) {
        if let Some(body) = chunk.strip_suffix(close) {
            let hit = body
                .match_indices(open)
                .find_map(|(i, _)| label(&body[i + open.len_utf8()..]).map(|title| (i, title)));
            if let Some((i, title)) = hit {
                out.push_str(&body[..i]);
                out.push('(');
                out.push_str(title);
                out.push(')');
                continue;
            }
        }
        out.push_str(chunk);
    }
    out
}
