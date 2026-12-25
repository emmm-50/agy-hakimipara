//! Pure wake-snapshot compact formatting and session-memory deduplication.
use std::collections::HashSet;

pub struct ChatMessage {
    pub at: String,
    pub is_self: bool,
    pub is_owner: bool,
    pub sender: String,
    /// Already trimmed by JS to preserve UTF-16 whitespace semantics.
    pub body: String,
    pub has_media: bool,
    pub message_id: String,
    /// Opaque JS SameValueZero key; empty when messageId is falsy.
    pub message_id_key: String,
    pub first_media_summary: String,
    pub media_count: usize,
    pub forward_ids: Vec<String>,
    pub has_quote: bool,
    pub quote_sender: String,
    /// Already truncated by JS using md-to-plain.js truncateText(..., 140).
    pub quote_text: String,
    /// Opaque JS SameValueZero key; empty when replyToMessageId is falsy.
    pub reply_to_key: String,
    pub preview: bool,
    pub seq_matches_trigger: bool,
}

pub enum CompactMessage {
    Empty,
    Raw(String),
    Chat(ChatMessage),
}

pub struct WakeSnapshot {
    pub focused: bool,
    pub recent: Vec<CompactMessage>,
    pub messages: Vec<CompactMessage>,
    pub trigger: Option<CompactMessage>,
}

fn insert_visible_id(msg: &CompactMessage, visible_ids: &mut HashSet<String>) {
    if let CompactMessage::Chat(chat) = msg {
        if !chat.message_id_key.is_empty() {
            visible_ids.insert(chat.message_id_key.clone());
        }
    }
}

fn format_compact_chat_line(msg: &CompactMessage, visible_ids: &mut HashSet<String>) -> String {
    let msg = match msg {
        CompactMessage::Empty => return String::new(),
        CompactMessage::Raw(text) => return text.clone(),
        CompactMessage::Chat(chat) => chat,
    };
    let at = if msg.at.is_empty() {
        String::new()
    } else {
        format!("{} ", msg.at)
    };
    let who = if msg.is_self {
        "我".to_owned()
    } else {
        let owner = if msg.is_owner { "【主人】" } else { "" };
        let name = if msg.sender.is_empty() {
            "群友"
        } else {
            &msg.sender
        };
        format!("{owner}{name}")
    };
    let mut body = msg.body.clone();
    if msg.has_media && !msg.message_id_key.is_empty() {
        let stripped = msg
            .first_media_summary
            .strip_prefix('[')
            .unwrap_or(&msg.first_media_summary);
        let stripped = stripped.strip_suffix(']').unwrap_or(stripped);
        let first_summary = if stripped.is_empty() {
            "图片"
        } else {
            stripped
        };
        let count_suffix = if msg.media_count > 1 {
            format!("×{}", msg.media_count)
        } else {
            String::new()
        };
        let media_tag = format!(
            "[{first_summary}{count_suffix} messageId={}]",
            msg.message_id
        );
        if body.is_empty()
            || body == "[图片]"
            || body == "[动画表情]"
            || body == format!("[{first_summary}]")
        {
            body = media_tag;
        } else {
            body = format!("{body} [messageId={}]", msg.message_id);
        }
    }
    if !msg.forward_ids.is_empty() {
        let tag = format!("[forwardId={}]", msg.forward_ids.join(","));
        if body.is_empty() {
            body = tag;
        } else {
            body = format!("{body} {tag}");
        }
    }
    let display_body = if body.is_empty() {
        "(空消息)"
    } else {
        body.as_str()
    };
    if msg.has_quote {
        let excerpt = if !msg.reply_to_key.is_empty() && visible_ids.contains(&msg.reply_to_key) {
            ""
        } else {
            msg.quote_text.as_str()
        };
        if !msg.reply_to_key.is_empty() {
            visible_ids.insert(msg.reply_to_key.clone());
        }
        let quote_sender = if msg.quote_sender.is_empty() {
            "群友"
        } else {
            &msg.quote_sender
        };
        if excerpt.is_empty() {
            return format!("{at}{who} → {quote_sender}: {display_body}");
        }
        return format!("{at}{who} → {quote_sender}「{excerpt}」: {display_body}");
    }
    format!("{at}{who}: {display_body}")
}

pub fn format_wake_snapshot_compact(snapshot: &WakeSnapshot) -> String {
    let mut visible_ids = HashSet::new();
    for msg in &snapshot.messages {
        insert_visible_id(msg, &mut visible_ids);
    }
    for msg in &snapshot.recent {
        insert_visible_id(msg, &mut visible_ids);
    }
    if let Some(CompactMessage::Chat(trigger)) = &snapshot.trigger {
        if !trigger.preview && !trigger.message_id_key.is_empty() {
            visible_ids.insert(trigger.message_id_key.clone());
        }
    }

    let mut lines = Vec::new();
    if !snapshot.recent.is_empty() {
        lines.push(if snapshot.focused {
            "【相关前情】".to_owned()
        } else {
            "【近期参考】".to_owned()
        });
        for msg in &snapshot.recent {
            let line = format_compact_chat_line(msg, &mut visible_ids);
            if !line.is_empty() {
                lines.push(line);
            }
        }
        if !snapshot.messages.is_empty() {
            lines.push("【新增消息】".to_owned());
        }
    }
    let last_idx = snapshot.messages.len().saturating_sub(1);
    for (i, msg) in snapshot.messages.iter().enumerate() {
        let line = format_compact_chat_line(msg, &mut visible_ids);
        if !line.is_empty() {
            let mark_trigger = snapshot.trigger.is_none()
                && i < last_idx
                && matches!(msg, CompactMessage::Chat(chat) if chat.seq_matches_trigger);
            lines.push(if mark_trigger {
                format!("[触发] {line}")
            } else {
                line
            });
        }
    }
    if let Some(trigger) = &snapshot.trigger {
        let t_line = format_compact_chat_line(trigger, &mut visible_ids);
        if !t_line.is_empty() {
            lines.push(format!("[触发] {t_line}"));
        }
    }
    lines.join("\n")
}

pub struct MemoryLine {
    pub raw: String,
    /// Already trimmed by JS to preserve UTF-16 whitespace semantics.
    pub trimmed: String,
}

pub struct DedupeResult {
    pub text: String,
    pub added_lines: Vec<String>,
}

/// Filters only against previously seen entries; never inserts newly added lines into `seen_lines`.
pub fn dedupe_session_memory_injection(
    clean: &str,
    has_seen: bool,
    seen_lines: &[String],
    lines: &[MemoryLine],
) -> DedupeResult {
    if clean.is_empty() {
        return DedupeResult {
            text: String::new(),
            added_lines: Vec::new(),
        };
    }
    if !has_seen {
        let added_lines = lines
            .iter()
            .filter(|line| !line.trimmed.is_empty() && !line.trimmed.starts_with('【'))
            .map(|line| line.trimmed.clone())
            .collect();
        return DedupeResult {
            text: clean.to_owned(),
            added_lines,
        };
    }
    let seen: HashSet<&str> = seen_lines.iter().map(String::as_str).collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut added_lines: Vec<String> = Vec::new();
    let mut pending_header: Option<&str> = None;
    for line in lines {
        if line.trimmed.is_empty() {
            continue;
        }
        if line.trimmed.starts_with('【') {
            pending_header = Some(&line.raw);
            continue;
        }
        if seen.contains(line.trimmed.as_str()) {
            continue;
        }
        if let Some(header) = pending_header.take() {
            kept.push(header);
        }
        kept.push(&line.raw);
        added_lines.push(line.trimmed.clone());
    }
    DedupeResult {
        text: kept.join("\n"),
        added_lines,
    }
}
