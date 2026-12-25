//! Direct reply classification, bubble splitting, and send-tool matching.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectReplyKind {
    Empty,
    Silent,
    Internal,
    Reply,
}

impl DirectReplyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Silent => "silent",
            Self::Internal => "internal",
            Self::Reply => "reply",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitPlan {
    pub spans: Vec<Utf16Span>,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectReplyPlan {
    pub kind: DirectReplyKind,
    pub cleaned: Utf16Span,
    pub split: SplitPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectReplyClassification {
    pub kind: DirectReplyKind,
    pub cleaned: String,
    pub messages: Vec<String>,
}

/// ECMAScript WhiteSpace + LineTerminator (matching JS String.prototype.trim and RegExp \s).
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

fn js_trim_start(s: &str) -> &str {
    let mut byte_idx = 0usize;
    for c in s.chars() {
        if is_js_whitespace(c) {
            byte_idx += c.len_utf8();
        } else {
            break;
        }
    }
    &s[byte_idx..]
}

fn js_trim_span(s: &str, base_utf16: usize) -> (&str, Utf16Span, usize) {
    let mut lead_bytes = 0usize;
    let mut lead_utf16 = 0usize;
    for c in s.chars() {
        if is_js_whitespace(c) {
            lead_bytes += c.len_utf8();
            lead_utf16 += c.len_utf16();
        } else {
            break;
        }
    }
    let after_lead = &s[lead_bytes..];
    let mut trail_bytes = 0usize;
    let mut trail_utf16 = 0usize;
    for c in after_lead.chars().rev() {
        if is_js_whitespace(c) {
            trail_bytes += c.len_utf8();
            trail_utf16 += c.len_utf16();
        } else {
            break;
        }
    }
    let trimmed = &after_lead[..after_lead.len() - trail_bytes];
    let trimmed_utf16 = utf16_len(trimmed);
    let start = base_utf16 + lead_utf16;
    let end = start + trimmed_utf16;
    let total_utf16 = lead_utf16 + trimmed_utf16 + trail_utf16;
    (trimmed, Utf16Span { start, end }, total_utf16)
}

fn strip_abuse_prefix(s: &str) -> (&str, usize) {
    const PREFIX: &[u8] = b"[abuse|gpt]";
    if s.as_bytes()
        .get(..PREFIX.len())
        .map_or(false, |head| head.eq_ignore_ascii_case(PREFIX))
    {
        (&s[PREFIX.len()..], PREFIX.len())
    } else {
        (s, 0)
    }
}

fn starts_with_ascii_ignore_case(s: &str, prefix: &str) -> bool {
    let prefix_bytes = prefix.as_bytes();
    s.as_bytes()
        .get(..prefix_bytes.len())
        .map_or(false, |head| head.eq_ignore_ascii_case(prefix_bytes))
}

fn contains_ascii_ignore_case(s: &str, needle: &str) -> bool {
    let needle_bytes = needle.as_bytes();
    if needle_bytes.is_empty() {
        return true;
    }
    s.as_bytes()
        .windows(needle_bytes.len())
        .any(|window| window.eq_ignore_ascii_case(needle_bytes))
}

fn is_punctuation_only(cleaned: &str) -> bool {
    !cleaned.is_empty()
        && cleaned
            .chars()
            .all(|c| matches!(c, '。' | '.' | '…' | '·') || is_js_whitespace(c))
}

fn matches_private_session(cleaned: &str) -> bool {
    const PREFIX: &str = "私聊会话";
    const SUFFIX: &str = "private:";
    let mut rest = cleaned;
    while let Some(idx) = rest.find(PREFIX) {
        let after_prefix = &rest[idx + PREFIX.len()..];
        let after_ws = js_trim_start(after_prefix);
        if starts_with_ascii_ignore_case(after_ws, SUFFIX) {
            return true;
        }
        rest = after_prefix;
    }
    false
}

fn matches_internal_reply(cleaned: &str) -> bool {
    const START_PREFIXES: &[&str] = &[
        "已收尾",
        "进入潜水",
        "本轮唤醒",
        "本轮已收尾",
        "已发送",
        "已标已读",
        "已标记已读",
    ];
    if START_PREFIXES.iter().any(|p| cleaned.starts_with(p)) {
        return true;
    }

    const ASCII_TOKENS: &[&str] = &[
        "unreadCount",
        "throughSeq",
        "preSleepWait",
        "qq_wait_for_messages",
        "qq_set_wake_config",
        "qq_mark_read",
        "qq_send_message",
    ];
    if ASCII_TOKENS
        .iter()
        .any(|token| contains_ascii_ignore_case(cleaned, token))
    {
        return true;
    }

    if cleaned.contains("保持不打扰") || cleaned.contains("无需回复") {
        return true;
    }

    matches_private_session(cleaned)
}

fn matches_tech_err(cleaned: &str) -> bool {
    let mut rest = cleaned;
    if let Some(first) = rest.chars().next() {
        if first == '⚠' || first == '❌' {
            rest = &rest[first.len_utf8()..];
            if let Some(after_vs16) = rest.strip_prefix('\u{FE0F}') {
                rest = after_vs16;
            }
            rest = js_trim_start(rest);
        }
    }

    const PREFIXES: &[&str] = &[
        "发送失败",
        "调用失败",
        "操作失败",
        "未授权",
        "Encountered error",
    ];
    PREFIXES
        .iter()
        .any(|prefix| starts_with_ascii_ignore_case(rest, prefix))
}

fn is_js_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn has_word_boundary_before(s: &str, byte_idx: usize) -> bool {
    byte_idx == 0 || !is_js_word_byte(s.as_bytes()[byte_idx - 1])
}

fn has_word_boundary_after(s: &str, byte_end: usize) -> bool {
    byte_end == s.len() || !is_js_word_byte(s.as_bytes()[byte_end])
}

fn matches_token_err(cleaned: &str) -> bool {
    if cleaned.contains("会话令牌") {
        return true;
    }

    let bytes = cleaned.as_bytes();

    // \bagent\s*token\b (ASCII case-insensitive)
    if bytes.len() >= 5 {
        for i in 0..=bytes.len() - 5 {
            if bytes[i..i + 5].eq_ignore_ascii_case(b"agent")
                && has_word_boundary_before(cleaned, i)
            {
                let after_ws = js_trim_start(&cleaned[i + 5..]);
                if starts_with_ascii_ignore_case(after_ws, "token")
                    && has_word_boundary_after(after_ws, 5)
                {
                    return true;
                }
            }
        }
    }

    // \btoken\s*无效 (ASCII case-insensitive)
    if bytes.len() >= 5 {
        for i in 0..=bytes.len() - 5 {
            if bytes[i..i + 5].eq_ignore_ascii_case(b"token")
                && has_word_boundary_before(cleaned, i)
            {
                let after_ws = js_trim_start(&cleaned[i + 5..]);
                if after_ws.starts_with("无效") {
                    return true;
                }
            }
        }
    }

    // \b403\s+Forbidden\b (ASCII case-insensitive)
    if bytes.len() >= 3 {
        for i in 0..=bytes.len() - 3 {
            if &bytes[i..i + 3] == b"403" && has_word_boundary_before(cleaned, i) {
                let after_code = &cleaned[i + 3..];
                let after_ws = js_trim_start(after_code);
                if after_ws.len() < after_code.len()
                    && starts_with_ascii_ignore_case(after_ws, "Forbidden")
                    && has_word_boundary_after(after_ws, 9)
                {
                    return true;
                }
            }
        }
    }

    false
}

pub fn is_silent_marker(text: &str) -> bool {
    let (trimmed, _, _) = js_trim_span(text, 0);
    trimmed.eq_ignore_ascii_case("[SILENT]")
}

pub fn is_send_tool_name(name: &str) -> bool {
    let suffix = match name
        .strip_prefix("mcp__onebot__qq_")
        .or_else(|| name.strip_prefix("mcp__onebot-safe__qq_"))
    {
        Some(rest) => rest,
        None => return false,
    };
    matches!(
        suffix,
        "send_group_message"
            | "send_private_message"
            | "reply"
            | "send_burst"
            | "send_message"
            | "send_sticker"
            | "send_self_image"
            | "send_generated_image"
            | "codex_generate_image"
    )
}

pub fn split_direct_reply_plan(cleaned: &str, max_bubbles: f64) -> SplitPlan {
    let mut spans = Vec::new();
    let mut base_utf16 = 0usize;
    for seg in cleaned.split('\n') {
        let (trimmed, span, seg_utf16) = js_trim_span(seg, base_utf16);
        if !trimmed.is_empty() {
            spans.push(span);
        }
        base_utf16 += seg_utf16 + 1;
    }
    let collapsed = !spans.is_empty() && !((spans.len() as f64) <= max_bubbles);
    SplitPlan { spans, collapsed }
}

pub fn split_direct_reply_messages_v2(cleaned: &str, max_bubbles: f64) -> Vec<String> {
    let lines: Vec<&str> = cleaned
        .split('\n')
        .map(|seg| js_trim_span(seg, 0).0)
        .filter(|seg| !seg.is_empty())
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    if (lines.len() as f64) <= max_bubbles {
        lines.into_iter().map(str::to_owned).collect()
    } else {
        vec![lines.join("\n")]
    }
}

fn classify_head(raw_plain: &str) -> (DirectReplyKind, &str, Utf16Span) {
    let (after_prefix, prefix_utf16) = strip_abuse_prefix(raw_plain);
    let (cleaned, cleaned_span, _) = js_trim_span(after_prefix, prefix_utf16);
    if cleaned.is_empty() {
        return (DirectReplyKind::Empty, "", Utf16Span { start: 0, end: 0 });
    }
    if is_silent_marker(cleaned) {
        return (DirectReplyKind::Silent, cleaned, cleaned_span);
    }
    if is_punctuation_only(cleaned)
        || matches_internal_reply(cleaned)
        || matches_tech_err(cleaned)
        || matches_token_err(cleaned)
    {
        return (DirectReplyKind::Internal, cleaned, cleaned_span);
    }
    (DirectReplyKind::Reply, cleaned, cleaned_span)
}

pub fn classify_direct_reply_plan(raw_plain: &str, max_bubbles: f64) -> DirectReplyPlan {
    let (kind, cleaned, cleaned_span) = classify_head(raw_plain);
    if kind != DirectReplyKind::Reply {
        return DirectReplyPlan {
            kind,
            cleaned: cleaned_span,
            split: SplitPlan {
                spans: Vec::new(),
                collapsed: false,
            },
        };
    }
    let split = split_direct_reply_plan(cleaned, max_bubbles);
    if split.spans.is_empty() {
        return DirectReplyPlan {
            kind: DirectReplyKind::Empty,
            cleaned: cleaned_span,
            split,
        };
    }
    DirectReplyPlan {
        kind: DirectReplyKind::Reply,
        cleaned: cleaned_span,
        split,
    }
}

pub fn classify_direct_reply_v2(raw_plain: &str, max_bubbles: f64) -> DirectReplyClassification {
    let (kind, cleaned, _) = classify_head(raw_plain);
    if kind != DirectReplyKind::Reply {
        return DirectReplyClassification {
            kind,
            cleaned: cleaned.to_owned(),
            messages: Vec::new(),
        };
    }
    let messages = split_direct_reply_messages_v2(cleaned, max_bubbles);
    if messages.is_empty() {
        return DirectReplyClassification {
            kind: DirectReplyKind::Empty,
            cleaned: cleaned.to_owned(),
            messages: Vec::new(),
        };
    }
    DirectReplyClassification {
        kind: DirectReplyKind::Reply,
        cleaned: cleaned.to_owned(),
        messages,
    }
}
