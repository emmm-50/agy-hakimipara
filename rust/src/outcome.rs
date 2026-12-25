//! Pure turn-outcome and direct-reply eligibility decisions for reserved2.

/// Pre-classification flags for deciding whether to inspect a direct reply.
/// `final_text` must already be trimmed by the caller (using JS trim semantics).
#[derive(Debug, Clone)]
pub struct DirectReplyInput<'a> {
    pub current_mode: &'a str,
    pub direct_reply_enabled: bool,
    pub completed: bool,
    pub key: &'a str,
    pub is_silent_turn: bool,
    pub send_tool_succeeded: bool,
    pub had_explicit_mark_read: bool,
    pub had_explicit_wake_config: bool,
    pub final_text: &'a str,
}

/// Returns whether direct-reply classification is allowed for this turn.
/// Passing only permits classification; it does not send or bypass safety checks.
pub fn should_consider_direct_reply(input: &DirectReplyInput<'_>) -> bool {
    input.current_mode == "reserved2"
        && input.direct_reply_enabled
        && input.completed
        && !input.key.is_empty()
        && !input.is_silent_turn
        && !input.send_tool_succeeded
        && !input.had_explicit_mark_read
        && !input.had_explicit_wake_config
        && !input.final_text.is_empty()
}

/// Inputs for planning reserved2 turn-end state transitions without side effects.
#[derive(Debug, Clone)]
pub struct TurnOutcomeInput<'a> {
    pub current_mode: &'a str,
    pub key: &'a str,
    pub is_silent_turn: bool,
    pub completed: bool,
    pub turn_start: f64,
    pub send_tool_succeeded: bool,
    pub direct_handled: bool,
    pub direct_replied: bool,
    pub last_action_at: f64,
    pub last_ai_reply_at: f64,
    pub no_action_count: f64,
    pub no_action_limit: f64,
    pub now: f64,
}

/// Pure outcome plan returned for non-silent reserved2 turns with a key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnOutcomePlan {
    pub count_changed: bool,
    pub no_action_count: f64,
    pub reset_wake_config: bool,
    pub turn_replied: bool,
    pub latency_ms: f64,
}

/// Computes the no-action counter transition, wake-config reset flag, reply status,
/// and turn latency. Returns `None` outside reserved2, without a key, or on silent turns.
pub fn plan_turn_outcome(input: &TurnOutcomeInput<'_>) -> Option<TurnOutcomePlan> {
    if input.current_mode != "reserved2" || input.key.is_empty() || input.is_silent_turn {
        return None;
    }

    let current_count = if input.no_action_count.is_nan() || input.no_action_count == 0.0 {
        0.0
    } else {
        input.no_action_count
    };
    let limit = if input.no_action_limit.is_nan() || input.no_action_limit == 0.0 {
        3.0
    } else {
        input.no_action_limit
    };

    let has_turn_start = input.turn_start > 0.0;
    let count_changed =
        input.send_tool_succeeded || input.direct_handled || (has_turn_start && input.completed);

    let (no_action_count, reset_wake_config) = if count_changed {
        let action_taken = input.send_tool_succeeded
            || input.direct_handled
            || (has_turn_start && input.last_action_at >= input.turn_start);
        if action_taken {
            (0.0, false)
        } else {
            let next = current_count + 1.0;
            if next >= limit {
                (0.0, true)
            } else {
                (next, false)
            }
        }
    } else {
        (current_count, false)
    };

    // Backoff clearing in the caller depends on turn_replied, not action_taken.
    let turn_replied = input.send_tool_succeeded
        || input.direct_replied
        || (has_turn_start && input.last_ai_reply_at >= input.turn_start);

    // Match JS Math.max(0, now - turnStart), which preserves NaN.
    let latency_ms = if has_turn_start {
        let diff = input.now - input.turn_start;
        if diff.is_nan() {
            f64::NAN
        } else {
            diff.max(0.0)
        }
    } else {
        0.0
    };

    Some(TurnOutcomePlan {
        count_changed,
        no_action_count,
        reset_wake_config,
        turn_replied,
        latency_ms,
    })
}
