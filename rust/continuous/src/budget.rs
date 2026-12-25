//! Incremental UTF-16 wake-snapshot budget tracker and compact renderer.

use std::collections::HashMap;

use crate::js::{js_to_number, js_to_string, js_trim, js_truthy};
use hakimi_bm25::compact::{
    format_wake_snapshot_compact, ChatMessage, CompactMessage, WakeSnapshot,
};
use serde_json::{Number, Value};

const RECENT_HEADER_FOCUSED: &str = "【相关前情】";
const RECENT_HEADER_DEFAULT: &str = "【近期参考】";
const UNREAD_HEADER: &str = "【新增消息】";
const TRIGGER_PREFIX_UTF16_LEN: usize = 5; // "[触发] "
const QUOTE_MAX_UTF16_LEN: usize = 140;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum IdKey {
    Str(String),
    Num(u64),
    BoolTrue,
    Unique(u64),
}

impl IdKey {
    fn to_compact_key(&self) -> String {
        match self {
            Self::Str(s) => format!("s:{s}"),
            Self::Num(bits) => format!("n:{bits}"),
            Self::BoolTrue => "b:1".to_owned(),
            Self::Unique(id) => format!("u:{id}"),
        }
    }
}

#[derive(Default)]
struct KeyState {
    visible_count: usize,
    recent_quotes: Vec<usize>,
    unread_quotes: Vec<usize>,
    trigger_quote: Option<usize>,
}

impl KeyState {
    fn active_excerpt_len(&self) -> usize {
        if self.visible_count > 0 {
            return 0;
        }
        if let Some(&len) = self.recent_quotes.first() {
            return len;
        }
        if let Some(&len) = self.unread_quotes.first() {
            return len;
        }
        self.trigger_quote.unwrap_or(0)
    }

    fn is_empty(&self) -> bool {
        self.visible_count == 0
            && self.recent_quotes.is_empty()
            && self.unread_quotes.is_empty()
            && self.trigger_quote.is_none()
    }
}

#[derive(Clone, Copy)]
enum Section {
    Recent,
    Unread,
    Trigger,
}

struct Entry {
    is_empty: bool,
    base_len: usize,
    message_id_key: Option<IdKey>,
    dedup_quote: Option<(IdKey, usize)>,
    adds_visible: bool,
    seq_matches_trigger: bool,
}

struct NormalizedMessage {
    compact: CompactMessage,
    message_id_key: Option<IdKey>,
    reply_to_key: Option<IdKey>,
    preview: bool,
    seq_matches_trigger: bool,
}

pub struct Budget {
    focused: bool,
    trigger_seq: i64,
    recent: Vec<Entry>,
    unread: Vec<Entry>,
    trigger: Option<Entry>,
    recent_non_empty: usize,
    unread_non_empty: usize,
    unread_trigger_match_count: usize,
    base_lines_len: usize,
    quote_excerpt_len: usize,
    keys: HashMap<IdKey, KeyState>,
    next_unique_id: u64,
}

impl Budget {
    pub fn new(focused: bool, trigger_seq: i64) -> Self {
        Self {
            focused,
            trigger_seq,
            recent: Vec::new(),
            unread: Vec::new(),
            trigger: None,
            recent_non_empty: 0,
            unread_non_empty: 0,
            unread_trigger_match_count: 0,
            base_lines_len: 0,
            quote_excerpt_len: 0,
            keys: HashMap::new(),
            next_unique_id: 0,
        }
    }

    pub fn push_unread(&mut self, msg: &Value) {
        let seq_matches_trigger = self.trigger_seq > 0
            && msg
                .get("seq")
                .and_then(Value::as_number)
                .is_some_and(|n| number_eq_i64(n, self.trigger_seq));
        let entry = self.build_entry(msg, seq_matches_trigger, true);
        if !entry.is_empty {
            self.unread_non_empty += 1;
        }
        if entry.seq_matches_trigger {
            self.unread_trigger_match_count += 1;
        }
        self.add_entry_accounting(&entry, Section::Unread);
        self.unread.push(entry);
    }

    pub fn pop_unread(&mut self) {
        if let Some(entry) = self.unread.pop() {
            if !entry.is_empty {
                self.unread_non_empty -= 1;
            }
            if entry.seq_matches_trigger {
                self.unread_trigger_match_count -= 1;
            }
            self.remove_entry_accounting(&entry, Section::Unread);
        }
    }

    pub fn set_trigger(&mut self, msg: Option<&Value>) {
        if let Some(old) = self.trigger.take() {
            self.remove_entry_accounting(&old, Section::Trigger);
        }
        if let Some(val) = msg.filter(|v| js_truthy(v)) {
            let entry = self.build_entry(val, false, false);
            self.add_entry_accounting(&entry, Section::Trigger);
            self.trigger = Some(entry);
        }
    }

    pub fn push_recent(&mut self, msg: &Value) {
        let entry = self.build_entry(msg, false, true);
        if !entry.is_empty {
            self.recent_non_empty += 1;
        }
        self.add_entry_accounting(&entry, Section::Recent);
        self.recent.push(entry);
    }

    pub fn pop_recent(&mut self) {
        if let Some(entry) = self.recent.pop() {
            if !entry.is_empty {
                self.recent_non_empty -= 1;
            }
            self.remove_entry_accounting(&entry, Section::Recent);
        }
    }

    pub fn len(&self) -> usize {
        let recent_header_lines = usize::from(!self.recent.is_empty());
        let unread_header_lines = usize::from(!self.recent.is_empty() && !self.unread.is_empty());
        let has_trigger_line = usize::from(self.trigger.as_ref().is_some_and(|t| !t.is_empty));
        let total_lines = recent_header_lines
            + self.recent_non_empty
            + unread_header_lines
            + self.unread_non_empty
            + has_trigger_line;
        if total_lines == 0 {
            return 0;
        }

        let recent_header_len = if recent_header_lines > 0 {
            utf16_len(if self.focused {
                RECENT_HEADER_FOCUSED
            } else {
                RECENT_HEADER_DEFAULT
            })
        } else {
            0
        };
        let unread_header_len = if unread_header_lines > 0 {
            utf16_len(UNREAD_HEADER)
        } else {
            0
        };

        let unread_trigger_marks = if self.trigger.is_none() {
            match self.unread.last() {
                Some(last) => {
                    self.unread_trigger_match_count - usize::from(last.seq_matches_trigger)
                }
                None => 0,
            }
        } else {
            0
        };
        let trigger_prefix_count = unread_trigger_marks + has_trigger_line;

        recent_header_len
            + unread_header_len
            + self.base_lines_len
            + self.quote_excerpt_len
            + trigger_prefix_count * TRIGGER_PREFIX_UTF16_LEN
            + (total_lines - 1)
    }

    fn build_entry(
        &mut self,
        msg: &Value,
        seq_matches_trigger: bool,
        allow_preview_visible: bool,
    ) -> Entry {
        let normalized =
            normalize_compact_message(msg, seq_matches_trigger, &mut self.next_unique_id);
        match normalized.compact {
            CompactMessage::Empty => Entry {
                is_empty: true,
                base_len: 0,
                message_id_key: None,
                dedup_quote: None,
                adds_visible: false,
                seq_matches_trigger: false,
            },
            CompactMessage::Raw(text) => Entry {
                is_empty: false,
                base_len: utf16_len(&text),
                message_id_key: None,
                dedup_quote: None,
                adds_visible: false,
                seq_matches_trigger: false,
            },
            CompactMessage::Chat(mut chat) => {
                let dedup_quote = if chat.has_quote {
                    normalized.reply_to_key.map(|rid| {
                        let delta = if chat.quote_text.is_empty() {
                            0
                        } else {
                            utf16_len(&chat.quote_text) + 2
                        };
                        chat.quote_text.clear();
                        (rid, delta)
                    })
                } else {
                    None
                };
                chat.seq_matches_trigger = false;
                let line = format_wake_snapshot_compact(&WakeSnapshot {
                    focused: false,
                    recent: Vec::new(),
                    messages: vec![CompactMessage::Chat(chat)],
                    trigger: None,
                });
                let adds_visible = allow_preview_visible || !normalized.preview;
                Entry {
                    is_empty: false,
                    base_len: utf16_len(&line),
                    message_id_key: normalized.message_id_key,
                    dedup_quote,
                    adds_visible,
                    seq_matches_trigger: normalized.seq_matches_trigger,
                }
            }
        }
    }

    fn add_entry_accounting(&mut self, entry: &Entry, section: Section) {
        self.base_lines_len += entry.base_len;
        if entry.adds_visible {
            if let Some(mid) = &entry.message_id_key {
                self.update_key(mid, |state| {
                    state.visible_count += 1;
                });
            }
        }
        if let Some((rid, delta)) = &entry.dedup_quote {
            let delta = *delta;
            self.update_key(rid, |state| match section {
                Section::Recent => state.recent_quotes.push(delta),
                Section::Unread => state.unread_quotes.push(delta),
                Section::Trigger => state.trigger_quote = Some(delta),
            });
        }
    }

    fn remove_entry_accounting(&mut self, entry: &Entry, section: Section) {
        self.base_lines_len -= entry.base_len;
        if let Some((rid, _)) = &entry.dedup_quote {
            self.update_key(rid, |state| match section {
                Section::Recent => {
                    state.recent_quotes.pop();
                }
                Section::Unread => {
                    state.unread_quotes.pop();
                }
                Section::Trigger => {
                    state.trigger_quote = None;
                }
            });
        }
        if entry.adds_visible {
            if let Some(mid) = &entry.message_id_key {
                self.update_key(mid, |state| {
                    state.visible_count -= 1;
                });
            }
        }
    }

    fn update_key<F>(&mut self, key: &IdKey, mutate: F)
    where
        F: FnOnce(&mut KeyState),
    {
        if let Some(state) = self.keys.get_mut(key) {
            let before = state.active_excerpt_len();
            mutate(state);
            let after = state.active_excerpt_len();
            self.quote_excerpt_len = self.quote_excerpt_len - before + after;
            if state.is_empty() {
                self.keys.remove(key);
            }
        } else {
            let mut state = KeyState::default();
            mutate(&mut state);
            let after = state.active_excerpt_len();
            self.quote_excerpt_len += after;
            if !state.is_empty() {
                self.keys.insert(key.clone(), state);
            }
        }
    }
}

pub fn render(packet: &Value) -> String {
    if !js_truthy(packet) || !packet.is_object() {
        return String::new();
    }
    let focused = packet.get("focused").is_some_and(js_truthy);
    let trigger_val = packet.get("trigger").filter(|v| js_truthy(v));
    let trigger_seq_val = if trigger_val.is_none() {
        packet.get("triggerSeq").filter(|v| js_to_number(v) > 0.0)
    } else {
        None
    };

    let mut next_unique_id = 0u64;
    let recent = packet
        .get("recent")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|msg| normalize_compact_message(msg, false, &mut next_unique_id).compact)
                .collect()
        })
        .unwrap_or_default();

    let messages = packet
        .get("messages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|msg| {
                    let seq_matches = trigger_seq_val
                        .is_some_and(|tseq| msg.get("seq").is_some_and(|s| js_strict_eq(s, tseq)));
                    normalize_compact_message(msg, seq_matches, &mut next_unique_id).compact
                })
                .collect()
        })
        .unwrap_or_default();

    let trigger =
        trigger_val.map(|msg| normalize_compact_message(msg, false, &mut next_unique_id).compact);

    format_wake_snapshot_compact(&WakeSnapshot {
        focused,
        recent,
        messages,
        trigger,
    })
}

fn normalize_compact_message(
    msg: &Value,
    seq_matches_trigger: bool,
    next_unique_id: &mut u64,
) -> NormalizedMessage {
    if !js_truthy(msg) {
        return NormalizedMessage {
            compact: CompactMessage::Empty,
            message_id_key: None,
            reply_to_key: None,
            preview: false,
            seq_matches_trigger: false,
        };
    }
    if let Some(raw) = msg.as_str() {
        return NormalizedMessage {
            compact: CompactMessage::Raw(raw.to_owned()),
            message_id_key: None,
            reply_to_key: None,
            preview: false,
            seq_matches_trigger: false,
        };
    }

    let message_id_val = msg.get("messageId").filter(|v| js_truthy(v));
    let message_id_key = message_id_val.and_then(|v| extract_id_key(v, next_unique_id));
    let has_media = msg.get("hasMedia").is_some_and(js_truthy) && message_id_val.is_some();

    let media_slice = if has_media {
        msg.get("media")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    } else {
        &[]
    };
    let first_media_summary = if has_media {
        media_slice
            .first()
            .and_then(|item| item.get("summary"))
            .filter(|v| js_truthy(v))
            .map(js_to_string)
            .unwrap_or_else(|| "[图片]".to_owned())
    } else {
        String::new()
    };

    let forward_ids = match msg.get("forwardIds").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => arr
            .iter()
            .map(|id| {
                if id.is_null() {
                    String::new()
                } else {
                    js_to_string(id)
                }
            })
            .collect(),
        _ => Vec::new(),
    };

    let quote_val = msg.get("quote").filter(|v| js_truthy(v));
    let has_quote = quote_val.is_some();
    let quote_sender = quote_val
        .and_then(|q| q.get("sender"))
        .filter(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default();
    let quote_text = if let Some(q) = quote_val {
        let raw_text = q
            .get("text")
            .filter(|v| !v.is_null())
            .map(js_to_string)
            .unwrap_or_default();
        truncate_utf16(&raw_text, QUOTE_MAX_UTF16_LEN)
    } else {
        String::new()
    };
    let reply_to_key = if has_quote {
        msg.get("replyToMessageId")
            .filter(|v| js_truthy(v))
            .and_then(|v| extract_id_key(v, next_unique_id))
    } else {
        None
    };

    let at = msg
        .get("at")
        .filter(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default();
    let sender = msg
        .get("sender")
        .filter(|v| js_truthy(v))
        .or_else(|| msg.get("userId").filter(|v| js_truthy(v)))
        .map(js_to_string)
        .unwrap_or_default();
    let body_raw = msg
        .get("text")
        .filter(|v| js_truthy(v))
        .or_else(|| msg.get("plain").filter(|v| js_truthy(v)))
        .map(js_to_string)
        .unwrap_or_default();
    let body = js_trim(&body_raw).to_owned();

    let preview = msg.get("preview").is_some_and(js_truthy);
    let chat = ChatMessage {
        at,
        is_self: msg.get("isSelf").is_some_and(js_truthy),
        is_owner: msg.get("isOwner").is_some_and(js_truthy),
        sender,
        body,
        has_media,
        message_id: message_id_val.map(js_to_string).unwrap_or_default(),
        message_id_key: message_id_key
            .as_ref()
            .map(IdKey::to_compact_key)
            .unwrap_or_default(),
        first_media_summary,
        media_count: media_slice.len(),
        forward_ids,
        has_quote,
        quote_sender,
        quote_text,
        reply_to_key: reply_to_key
            .as_ref()
            .map(IdKey::to_compact_key)
            .unwrap_or_default(),
        preview,
        seq_matches_trigger,
    };

    NormalizedMessage {
        compact: CompactMessage::Chat(chat),
        message_id_key,
        reply_to_key,
        preview,
        seq_matches_trigger,
    }
}

fn extract_id_key(v: &Value, next_unique_id: &mut u64) -> Option<IdKey> {
    if !js_truthy(v) {
        return None;
    }
    match v {
        Value::String(s) => Some(IdKey::Str(s.clone())),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            let bits = if f == 0.0 {
                0.0_f64.to_bits()
            } else {
                f.to_bits()
            };
            Some(IdKey::Num(bits))
        }
        Value::Bool(true) => Some(IdKey::BoolTrue),
        Value::Array(_) | Value::Object(_) => {
            *next_unique_id += 1;
            Some(IdKey::Unique(*next_unique_id))
        }
        Value::Null | Value::Bool(false) => None,
    }
}

fn js_strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(ix), Some(iy)) = (x.as_i64(), y.as_i64()) {
                ix == iy
            } else if let (Some(ux), Some(uy)) = (x.as_u64(), y.as_u64()) {
                ux == uy
            } else {
                x.as_f64() == y.as_f64()
            }
        }
        _ => false,
    }
}

fn number_eq_i64(n: &Number, target: i64) -> bool {
    if let Some(i) = n.as_i64() {
        i == target
    } else if let Some(u) = n.as_u64() {
        target >= 0 && u == target as u64
    } else if let Some(f) = n.as_f64() {
        f.is_finite() && f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER && (f as i64) == target
    } else {
        false
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn truncate_utf16(s: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    let mut units = 0usize;
    let mut end_byte = 0usize;
    for (idx, ch) in s.char_indices() {
        let w = ch.len_utf16();
        if units + w > limit {
            if end_byte == 0 {
                end_byte = idx + ch.len_utf8();
            }
            return s[..end_byte].to_owned();
        }
        units += w;
        end_byte = idx + ch.len_utf8();
    }
    s.to_owned()
}
