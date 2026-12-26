//! Local message and snapshot processing. One complete JSON request per call.
mod activity;
mod address;
mod audit;
pub use audit::usage as normalize_cli_usage;
mod backlog;
mod budget;
mod carry;
mod chain;
mod cli_events;
mod console;
mod content_guard;
pub fn sensitive_text(text: &str) -> bool {
    content_guard::sensitive(text)
}
mod context;
mod cross_group;
mod delay;
mod dispatch;
mod event;
mod facts;
mod finish;
mod hints;
mod history;
mod history_query;
mod history_store;
mod wire;
pub use history::open as open_history;
pub fn encode_effect_result(e: &HostEffect) -> String {
    e.result_json.clone().unwrap_or_else(|| "null".into())
}
mod host;
pub use host::{Effect as HostEffect, Host, Output as HostOutput};
pub mod image_request;
mod incoming;
mod ingest;
mod interaction;
mod js;
mod ledger;
pub mod legacy_db;
mod lexicon;
mod local_hints;
mod media;
mod memory_care;
mod memory_tools;
mod message;
mod notice;
mod outbound;
mod plain;
mod profiles;
mod recall;
mod reminders;
mod repeat;
mod role;
mod rotation;
mod route;
mod segments;
mod send_tool;
mod session_clock;
mod session_memory;
mod session_policy;
mod session_reply;
mod session_store;
mod session_tools;
mod sessions;
mod wait_tool;
mod wake_config;
mod wake_rate;
pub use sessions::Sessions;
mod shared;
mod speaker;
mod staged;
mod stream;
mod tool_bridge;
mod usage_records;
mod view;
pub mod voice_text;
pub use view::sanitize_str;

use serde_json::Value;
use std::collections::HashSet;

/// Return encoded JSON because a JS preview may end in an isolated high surrogate.
pub fn process(input: &Value) -> serde_json::Result<String> {
    process_owned(input.clone())
}

pub fn process_owned(input: Value) -> serde_json::Result<String> {
    process_with_history(input, None)
}

pub fn process_with_history(
    input: Value,
    db: Option<&rusqlite::Connection>,
) -> serde_json::Result<String> {
    const ERROR: &str = r#"{"error":"history_failed"}"#;
    let Ok(tx) = history::transaction(&input, db) else {
        return Ok(ERROR.into());
    };
    let Ok((output, escapes)) = process_value(input, db, false) else {
        return Ok(ERROR.into());
    };
    let encoded = encode(&output, escapes)?;
    if tx.is_some_and(|tx| tx.commit().is_err()) {
        return Ok(ERROR.into());
    }
    Ok(encoded)
}

pub(crate) fn process_value(
    mut input: Value,
    db: Option<&rusqlite::Connection>,
    session: bool,
) -> rusqlite::Result<(Value, Vec<(char, u16)>)> {
    if (session && input["op"] == "tick")
        || matches!(input["op"].as_str(), Some("enqueue" | "resume" | "fire"))
    {
        return Ok((incoming::schedule(input, db, session)?, Vec::new()));
    }
    let incoming = input["op"] == "incoming";
    let delivery = if input["op"] == "deliver" {
        let Some(route) = incoming::consume_ready(&mut input, session) else {
            return Ok((
                serde_json::json!({"st":input["st"].take(),"turn":null}),
                Vec::new(),
            ));
        };
        Some(route)
    } else {
        None
    };
    let finish_turn = incoming || delivery.is_some();
    let stored = incoming && incoming::append(&mut input);
    if stored {
        if let Some(db) = db {
            history::record_incoming(db, &input)?;
        }
    }
    let mut cuts = PreviewCuts::new(&input);
    let mut output = match input.get("op").and_then(Value::as_str) {
        Some("searchHistory" | "getHistoryContext" | "listHistoryPage") => match db {
            None => serde_json::json!({"ok":false,"error":"history_disabled","items":[]}),
            Some(_) if input["sessionAllowed"] == false || input["enabled"] == false => {
                serde_json::json!({"ok":false,"error":"invalid_scope","items":[]})
            }
            Some(db) => history_query::query(db, &input, &mut cuts)?,
        },
        Some("deliver") => event::process_routed(&input, &mut cuts, delivery.unwrap()),
        Some("message") => message::process(&input, &mut cuts),
        Some("event") => event::process(&input, &mut cuts),
        Some("incoming") => incoming::turn(&input, stored, &mut cuts),
        _ => chain::snapshot(&input, &mut cuts),
    };
    let sent = if finish_turn {
        incoming::sent_records(&input, &output, &mut cuts)
    } else {
        vec![]
    };
    let escapes = cuts.escapes;
    if finish_turn {
        if let Some(db) = db {
            history::record_sent(db, &input, &output)?;
        }
        output = incoming::finish(input, stored, output, sent);
    }
    Ok((output, escapes))
}

pub(crate) fn encode(output: &Value, escapes: Vec<(char, u16)>) -> serde_json::Result<String> {
    let mut encoded = serde_json::to_string(output)?;
    for (marker, unit) in escapes {
        encoded = encoded.replace(marker, &format!("\\u{unit:04x}"));
    }
    Ok(encoded)
}

// Budgeting must count a split surrogate as one code unit. A marker lives only
// for this request, is absent from all decoded keys and values, and is never
// exposed outside the JSON encoder. Normal previews need no substitution.
struct PreviewCuts<'a> {
    input: &'a Value,
    escapes: Vec<(char, u16)>,
    reserved: HashSet<char>,
}

impl<'a> PreviewCuts<'a> {
    fn new(input: &'a Value) -> Self {
        Self {
            input,
            escapes: Vec::new(),
            reserved: HashSet::new(),
        }
    }

    fn reserve(&mut self, text: &str) {
        self.reserved.extend(
            text.chars()
                .filter(|c| ('\u{e000}'..='\u{f8ff}').contains(c)),
        );
    }

    fn slice(&mut self, text: &str, max_units: usize) -> String {
        let mut remaining = max_units;
        for (offset, ch) in text.char_indices() {
            if remaining < ch.len_utf16() {
                let mut prefix = text[..offset].to_owned();
                if remaining == 1 {
                    let high = ch.encode_utf16(&mut [0; 2])[0];
                    prefix.push(self.marker(high));
                }
                return prefix;
            }
            remaining -= ch.len_utf16();
        }
        text.to_owned()
    }

    fn marker(&mut self, high: u16) -> char {
        if let Some(&(marker, _)) = self.escapes.iter().find(|(_, unit)| *unit == high) {
            return marker;
        }
        // serde_json emits private-use characters literally, including inputs
        // that originally used JSON escapes.
        let occupied: HashSet<_> = self
            .input
            .to_string()
            .chars()
            .filter(|c| ('\u{e000}'..='\u{f8ff}').contains(c))
            .chain(self.escapes.iter().map(|&(c, _)| c))
            .collect();
        let marker = ('\u{e000}'..='\u{f8ff}')
            .find(|c| !occupied.contains(c) && !self.reserved.contains(c))
            .expect("no free BMP preview marker");
        self.escapes.push((marker, high));
        marker
    }
}

/// A deployed executable owns its adjacent data folder. Cargo builds keep the
/// existing isolated workspace. Neither path depends on cwd, HOME or source files.
pub fn data_root() -> std::path::PathBuf {
    let exe = std::env::current_exe().expect("executable path");
    let dir = exe.parent().expect("executable directory");
    if let Some(parent) = dir
        .parent()
        .filter(|p| p.ends_with(".local-rust/continuous-target"))
    {
        return parent.parent().unwrap().to_owned();
    }
    dir.join("hakimi-data")
}

pub use host::valid_conversation_id;
