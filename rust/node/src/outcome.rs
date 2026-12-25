use hakimi_bm25::outcome::{self, DirectReplyInput, TurnOutcomeInput};
use napi_derive::napi;

#[napi(object)]
pub struct DirectReplyOptions {
    pub current_mode: String,
    pub direct_reply_enabled: bool,
    pub completed: bool,
    pub key: String,
    pub is_silent_turn: bool,
    pub send_tool_succeeded: bool,
    pub had_explicit_mark_read: bool,
    pub had_explicit_wake_config: bool,
    pub final_text: String,
}

#[napi]
pub fn should_consider_direct_reply(opts: DirectReplyOptions) -> bool {
    outcome::should_consider_direct_reply(&DirectReplyInput {
        current_mode: &opts.current_mode,
        direct_reply_enabled: opts.direct_reply_enabled,
        completed: opts.completed,
        key: &opts.key,
        is_silent_turn: opts.is_silent_turn,
        send_tool_succeeded: opts.send_tool_succeeded,
        had_explicit_mark_read: opts.had_explicit_mark_read,
        had_explicit_wake_config: opts.had_explicit_wake_config,
        final_text: &opts.final_text,
    })
}

#[napi(object)]
pub struct TurnOutcomeOptions {
    pub current_mode: String,
    pub key: String,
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

#[napi(object)]
pub struct TurnOutcomePlan {
    pub count_changed: bool,
    pub no_action_count: f64,
    pub reset_wake_config: bool,
    pub turn_replied: bool,
    pub latency_ms: f64,
}

#[napi]
pub fn plan_turn_outcome(opts: TurnOutcomeOptions) -> Option<TurnOutcomePlan> {
    outcome::plan_turn_outcome(&TurnOutcomeInput {
        current_mode: &opts.current_mode,
        key: &opts.key,
        is_silent_turn: opts.is_silent_turn,
        completed: opts.completed,
        turn_start: opts.turn_start,
        send_tool_succeeded: opts.send_tool_succeeded,
        direct_handled: opts.direct_handled,
        direct_replied: opts.direct_replied,
        last_action_at: opts.last_action_at,
        last_ai_reply_at: opts.last_ai_reply_at,
        no_action_count: opts.no_action_count,
        no_action_limit: opts.no_action_limit,
        now: opts.now,
    })
    .map(|plan| TurnOutcomePlan {
        count_changed: plan.count_changed,
        no_action_count: plan.no_action_count,
        reset_wake_config: plan.reset_wake_config,
        turn_replied: plan.turn_replied,
        latency_ms: plan.latency_ms,
    })
}
