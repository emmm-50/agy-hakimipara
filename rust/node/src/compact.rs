use hakimi_bm25::compact;
use napi_derive::napi;

#[napi(object)]
pub struct JsCompactMessage {
    pub is_empty: bool,
    pub is_raw: bool,
    pub at: String,
    pub is_self: bool,
    pub is_owner: bool,
    pub sender: String,
    pub body: String,
    pub has_media: bool,
    pub message_id: String,
    pub message_id_key: String,
    pub first_media_summary: String,
    pub media_count: u32,
    pub forward_ids: Vec<String>,
    pub has_quote: bool,
    pub quote_sender: String,
    pub quote_text: String,
    pub reply_to_key: String,
    pub preview: bool,
    pub seq_matches_trigger: bool,
}

#[napi(object)]
pub struct JsCompactWakeSnapshot {
    pub focused: bool,
    pub recent: Vec<JsCompactMessage>,
    pub messages: Vec<JsCompactMessage>,
    pub trigger: Option<JsCompactMessage>,
}

#[napi(object)]
pub struct JsMemoryLine {
    pub raw: String,
    pub trimmed: String,
}

#[napi(object)]
pub struct JsDedupeResult {
    pub text: String,
    pub added_lines: Vec<String>,
}

fn into_core_message(msg: JsCompactMessage) -> compact::CompactMessage {
    if msg.is_empty {
        return compact::CompactMessage::Empty;
    }
    if msg.is_raw {
        return compact::CompactMessage::Raw(msg.body);
    }
    compact::CompactMessage::Chat(compact::ChatMessage {
        at: msg.at,
        is_self: msg.is_self,
        is_owner: msg.is_owner,
        sender: msg.sender,
        body: msg.body,
        has_media: msg.has_media,
        message_id: msg.message_id,
        message_id_key: msg.message_id_key,
        first_media_summary: msg.first_media_summary,
        media_count: msg.media_count as usize,
        forward_ids: msg.forward_ids,
        has_quote: msg.has_quote,
        quote_sender: msg.quote_sender,
        quote_text: msg.quote_text,
        reply_to_key: msg.reply_to_key,
        preview: msg.preview,
        seq_matches_trigger: msg.seq_matches_trigger,
    })
}

#[napi]
pub fn format_wake_snapshot_compact(snapshot: JsCompactWakeSnapshot) -> String {
    let core = compact::WakeSnapshot {
        focused: snapshot.focused,
        recent: snapshot.recent.into_iter().map(into_core_message).collect(),
        messages: snapshot
            .messages
            .into_iter()
            .map(into_core_message)
            .collect(),
        trigger: snapshot.trigger.map(into_core_message),
    };
    compact::format_wake_snapshot_compact(&core)
}

#[napi]
pub fn dedupe_session_memory_injection(
    clean: String,
    has_seen: bool,
    seen_lines: Vec<String>,
    lines: Vec<JsMemoryLine>,
) -> JsDedupeResult {
    let core_lines: Vec<_> = lines
        .into_iter()
        .map(|line| compact::MemoryLine {
            raw: line.raw,
            trimmed: line.trimmed,
        })
        .collect();
    let result =
        compact::dedupe_session_memory_injection(&clean, has_seen, &seen_lines, &core_lines);
    JsDedupeResult {
        text: result.text,
        added_lines: result.added_lines,
    }
}
