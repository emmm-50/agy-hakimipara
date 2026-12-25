//! Pure address checks from bridge.js isDirectedAtAi and scheduleWakeV2.
use crate::js::js_trim;

fn line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn contains_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

fn starts_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.starts_with(word))
}

// Only the gap before the alternative is bounded, in non-Unicode JS regex units.
fn follows(mut tail: &str, mut remaining: usize, stop: fn(char) -> bool, words: &[&str]) -> bool {
    while let Some(c) = tail.chars().next() {
        if starts_any(tail, words) {
            return true;
        }
        if stop(c) || c.len_utf16() > remaining {
            break;
        }
        remaining -= c.len_utf16();
        tail = &tail[c.len_utf8()..];
    }
    false
}

pub(crate) fn directed_at_ai(text: &str) -> bool {
    let lower = text.to_lowercase();
    // JS \b uses ASCII word characters. The two 比.* alternatives already
    // require 强 or 弱, which are independently accepted anywhere.
    let ai = contains_any(
        &lower,
        &[
            "gemini",
            "claude",
            "gpt",
            "哈基米",
            "小猫",
            "猫猫",
            "人工智障",
            "机器人",
            "模型",
        ],
    ) || lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|word| word == "ai");
    if ai
        && contains_any(
            &lower,
            &[
                "强",
                "弱",
                "行不行",
                "能不能",
                "会不会",
                "是不是",
                "一半",
                "水平",
                "垃圾",
                "废物",
                "白嫖",
                "菜",
                "不如",
                "厉害",
                "赢",
                "输",
                "?",
                "？",
                "吗",
                "呢",
                "吧",
                "怎么",
                "为什么",
                "哪",
                "谁",
            ],
        )
    {
        return true;
    }
    for (i, pronoun) in lower.match_indices(['你', '您']) {
        let tail = &lower[i + pronoun.len()..];
        if i == 0
            && starts_any(
                tail,
                &["是不是", "行不行", "能不能", "会不会", "觉得", "有", "没有"],
            )
        {
            return true;
        }
        if follows(
            tail,
            10,
            line_break,
            &[
                "吗",
                "呢",
                "？",
                "?",
                "怎么",
                "是不是",
                "能不能",
                "行不行",
                "有没有",
                "有",
                "没有",
                "比",
                "不如",
                "强",
                "弱",
                "一半",
                "厉害",
                "垃圾",
                "菜",
                "赢",
                "输",
            ],
        ) {
            return true;
        }
        // Unlike dot, [^？?。！!] includes line breaks.
        if tail.strip_prefix('是').is_some_and(|rest| {
            follows(
                rest,
                14,
                |c| "？?。！!".contains(c),
                &["还是", "或者", "吗", "么", "？", "?"],
            )
        }) {
            return true;
        }
    }
    contains_any(&lower, &["人呢", "回我", "理我", "在不在", "装死", "说话"])
}

// ECMAScript non-u /i canonicalizes individual UTF-16 code units. Expansions
// and mappings from non-ASCII to ASCII are not used.
fn canonical(c: char) -> char {
    if c.len_utf16() > 1 {
        return c;
    }
    let mut upper = c.to_uppercase();
    let first = upper.next().unwrap();
    if upper.next().is_some() || first.len_utf16() > 1 || (!c.is_ascii() && first.is_ascii()) {
        c
    } else {
        first
    }
}

fn matches_role(plain: &str, role: &str) -> bool {
    let mut chars = plain.chars();
    for expected in role.chars() {
        let Some(actual) = chars.next() else {
            return false;
        };
        if actual != expected && canonical(actual) != canonical(expected) {
            return false;
        }
    }
    chars.next().is_none_or(|c| {
        ",，?？!！你".contains(c) || c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
    })
}

pub(crate) fn role_call(plain: &str, role: &str, has_reply: bool, quote_self: bool) -> bool {
    if has_reply && !quote_self {
        return false;
    }
    let role = js_trim(role);
    if role.is_empty() {
        return false;
    }
    let role = role
        .strip_prefix('大')
        .filter(|rest| rest.chars().next().is_some_and(|c| !line_break(c)))
        .unwrap_or(role);
    let plain = js_trim(plain);
    matches_role(plain, role)
        || plain
            .strip_prefix('大')
            .is_some_and(|rest| matches_role(rest, role))
}
