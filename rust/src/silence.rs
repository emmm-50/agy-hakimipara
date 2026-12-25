//! Pure decision logic for silence/wake judgment (`src/silence-judge.js`).
//!
//! Covers the non-passthrough branch of `evaluate`: 4-dimensional scoring,
//! skip/block decision for `active`/`shadow` modes, reason joining, and verdict.
//! Direct-wake, private-chat, and `mode == "off"` bypasses remain in the caller.

/// Inputs to the non-passthrough pure evaluator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SilenceInput<'a> {
    /// Already trimmed by JS (`String(text ?? '').trim()`).
    pub text: &'a str,
    pub reason: &'a str,
    /// Whether the bot sent a message within the last 3 minutes.
    pub recent_self: bool,
    pub mode: &'a str,
    pub threshold: f64,
}

/// Output of the pure decision step.
#[derive(Debug, Clone, PartialEq)]
pub struct SilenceDecision {
    pub speak: bool,
    pub blocked: bool,
    pub bypassed: bool,
    pub would_skip: bool,
    pub score: f64,
    pub reason: String,
    pub verdict: &'static str,
}

fn is_noise_char(c: char) -> bool {
    // Matches /[哈啊哦嗯哼啧呃额呵嘿嘻呀哇草艹卧槽牛批nb6？?！!。.、,~～]/i
    // In ECMAScript non-unicode /i mode, no non-ASCII char folds to ASCII 'n' or 'b'.
    matches!(
        c,
        '哈' | '啊'
            | '哦'
            | '嗯'
            | '哼'
            | '啧'
            | '呃'
            | '额'
            | '呵'
            | '嘿'
            | '嘻'
            | '呀'
            | '哇'
            | '草'
            | '艹'
            | '卧'
            | '槽'
            | '牛'
            | '批'
            | 'n'
            | 'N'
            | 'b'
            | 'B'
            | '6'
            | '？'
            | '?'
            | '！'
            | '!'
            | '。'
            | '.'
            | '、'
            | ','
            | '~'
            | '～'
    )
}

fn is_engaging_topic_char(c: char) -> bool {
    // Matches /[?？吗呢啥怎么为啥为什么谁哪推荐看看试试帮觉得意思好不好]/
    matches!(
        c,
        '?' | '？'
            | '吗'
            | '呢'
            | '啥'
            | '怎'
            | '么'
            | '为'
            | '什'
            | '谁'
            | '哪'
            | '推'
            | '荐'
            | '看'
            | '试'
            | '帮'
            | '觉'
            | '得'
            | '意'
            | '思'
            | '好'
            | '不'
    )
}

/// Equivalent to `NOISE_ONLY_RE.test(text)` in `src/silence-judge.js`.
///
/// Original pattern:
/// `/^(?:[哈啊哦嗯哼啧呃额呵嘿嘻呀哇草艹卧槽牛批nb6？?！!。.、,~～]+|\[(?:表情|动画表情|图片|语音|视频)[^\]]*\]|\d{1,6}|[a-zA-Z]{1,3}|[+＋]1|确实|好耶|收到|行吧|可以|懂了|乐|典|绷|急|寄|笑死|哈哈+|[123456]+)$/i`
fn is_noise_only(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }

    // Branch 1: noise character class (also subsumes `哈哈+`).
    if text.chars().all(is_noise_char) {
        return true;
    }

    // Branch 2: `\[(?:表情|动画表情|图片|语音|视频)[^\]]*\]`
    if let Some(inner) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        const MEDIA_TAGS: [&str; 5] = ["表情", "动画表情", "图片", "语音", "视频"];
        if let Some(rest) = MEDIA_TAGS.iter().find_map(|tag| inner.strip_prefix(tag)) {
            if !rest.contains(']') {
                return true;
            }
        }
    }

    // Branches 3, 4, and last: `\d{1,6}`, `[a-zA-Z]{1,3}`, `[123456]+` (ASCII only in JS).
    let bytes = text.as_bytes();
    if (1..=6).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_digit) {
        return true;
    }
    if (1..=3).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_alphabetic) {
        return true;
    }
    if bytes.iter().all(|b| (b'1'..=b'6').contains(b)) {
        return true;
    }

    // Remaining exact alternatives: `[+＋]1` and fixed short phrases.
    matches!(
        text,
        "+1" | "＋1"
            | "确实"
            | "好耶"
            | "收到"
            | "行吧"
            | "可以"
            | "懂了"
            | "乐"
            | "典"
            | "绷"
            | "急"
            | "寄"
            | "笑死"
    )
}

fn round_to_2(x: f64) -> f64 {
    let rounded = (x * 100.0).round() / 100.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// Evaluates the non-passthrough 4-dimension silence decision.
pub fn evaluate_silence(input: SilenceInput<'_>) -> SilenceDecision {
    let mut score = 0.28_f64;
    let mut reasons = Vec::with_capacity(4);

    // 1. Noise / short exclamation penalty vs. message length (UTF-16 code units).
    let text = input.text;
    let utf16_len = text.encode_utf16().count();
    if text.is_empty() || is_noise_only(text) {
        score -= 0.25;
        reasons.push("纯水短句/感叹词");
    } else if utf16_len >= 16 {
        score += 0.28;
        reasons.push("信息量充足");
    } else if utf16_len >= 8 {
        score += 0.14;
        reasons.push("中等长度");
    }

    // 2. Question / help / discussion signal.
    if text.chars().any(is_engaging_topic_char) {
        score += 0.22;
        reasons.push("包含讨论/提问信号");
    }

    // 3. Recent bot conversation continuity.
    if input.recent_self {
        score += 0.25;
        reasons.push("处于猫猫近期对话流");
    }

    // 4. Keyword trigger vs. pure random probability.
    if input.reason.starts_with("keyword:") {
        score += 0.12;
        reasons.push("命中关键词");
    }

    let bounded_score = round_to_2(score).clamp(0.0, 1.0);
    let should_skip = bounded_score < input.threshold;
    let blocked = input.mode == "active" && should_skip;
    let summary_reason = if reasons.is_empty() {
        "常规评估".to_owned()
    } else {
        reasons.join(" + ")
    };
    let verdict = if blocked {
        "blocked"
    } else if should_skip {
        "shadow_skip"
    } else {
        "pass"
    };

    SilenceDecision {
        speak: !blocked,
        blocked,
        bypassed: false,
        would_skip: should_skip,
        score: bounded_score,
        reason: summary_reason,
        verdict,
    }
}
