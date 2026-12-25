//! Per-turn assistant text state machine over raw UTF-16 code units.
use std::collections::HashMap;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TurnText {
    pub text: Vec<u16>,
    pub final_text: Vec<u16>,
}

#[derive(Debug, Default)]
pub struct TurnCollector {
    turns: HashMap<u32, TurnText>,
}

impl TurnCollector {
    pub fn new() -> Self {
        Self {
            turns: HashMap::new(),
        }
    }

    /// Starts or resets a turn's accumulated buffers.
    pub fn start(&mut self, turn_id: u32) {
        self.turns.insert(turn_id, TurnText::default());
    }

    /// Clears `final_text` for an active turn on `tool/call` or `tool/result`.
    pub fn on_tool(&mut self, turn_id: u32) {
        if let Some(turn) = self.turns.get_mut(&turn_id) {
            turn.final_text.clear();
        }
    }

    /// Appends raw UTF-16 units to `text` and replaces `final_text` when non-blank.
    pub fn on_message(&mut self, turn_id: u32, units: &[u16], has_non_whitespace: bool) {
        if let Some(turn) = self.turns.get_mut(&turn_id) {
            turn.text.extend_from_slice(units);
            if has_non_whitespace {
                turn.final_text.clear();
                turn.final_text.extend_from_slice(units);
            }
        }
    }

    /// Removes and returns the accumulated buffers for an active turn.
    pub fn end(&mut self, turn_id: u32) -> Option<TurnText> {
        self.turns.remove(&turn_id)
    }

    pub fn has(&self, turn_id: u32) -> bool {
        self.turns.contains_key(&turn_id)
    }

    pub fn size(&self) -> usize {
        self.turns.len()
    }
}
