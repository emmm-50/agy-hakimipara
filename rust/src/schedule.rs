//! Pure wake-scheduling plan computation extracted from `scheduleWakeV2`.

use crate::wake::{
    compute_message_merge_delay, js_max, js_min, js_num_or, should_apply_message_merge,
    MessageMergeDelayInput, DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
};

#[derive(Debug, Clone)]
pub struct WakeScheduleInput {
    /// Raw reason converted with JS `String(reason ?? '')`.
    pub reason: String,
    /// Reason already trimmed with JS `String(reason ?? '').trim()`.
    pub clean_reason: String,
    pub now: f64,
    pub direct: bool,
    pub batch_ms: f64,
    pub direct_ms: f64,
    pub replayed: bool,
    pub merge_enabled: bool,
    pub merge_wait_ms: f64,
    pub merge_max_wait_ms: f64,
    pub msg_time: f64,
    pub has_msg: bool,
    pub msg_has_media: bool,
    pub msg_has_forward: bool,
    pub msg_plain_non_empty: bool,
    pub msg_unfinished: bool,
    pub last_incoming_at: f64,
    pub last_sent: f64,
    pub warm_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WakeSchedulePlan {
    pub delay_ms: f64,
    pub first_at: f64,
    pub deadline_at: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct PendingWakeInput {
    pub seq: f64,
    pub priority: f64,
    pub current_priority: f64,
    pub pending_seq: f64,
    pub direct: bool,
    pub deadline_at: f64,
    pub due_at: f64,
    pub now: f64,
    pub direct_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingWakePlan {
    pub replace: bool,
    pub deadline_at: f64,
    /// `None` means the caller should delegate to `extendPendingMessageMergeV2`.
    pub arm_delay_ms: Option<f64>,
}

/// Computes the wake plan for the final section of `scheduleWakeV2`.
pub fn plan_wake_schedule(input: &WakeScheduleInput) -> WakeSchedulePlan {
    let use_merge =
        !input.direct && input.merge_enabled && should_apply_message_merge(&input.clean_reason);
    let msg_at = if input.replayed && input.merge_enabled && input.msg_time > 0.0 {
        js_min(input.now, input.msg_time)
    } else {
        0.0
    };
    let warm_fast = !input.replayed
        && use_merge
        && input.merge_wait_ms == 4000.0
        && input.reason.starts_with("speakerProb:")
        && input.last_sent > 0.0
        && input.warm_ms > 0.0
        && input.now - input.last_sent < input.warm_ms
        && input.has_msg
        && !input.msg_has_media
        && !input.msg_has_forward
        && input.msg_plain_non_empty
        && !input.msg_unfinished;
    let first_at = if use_merge {
        js_num_or(msg_at, input.now)
    } else {
        0.0
    };
    let deadline_at = if input.direct {
        js_num_or(msg_at, input.now) + input.direct_ms
    } else {
        0.0
    };
    let delay_ms = if input.direct {
        js_max(0.0, deadline_at - input.now)
    } else if use_merge && msg_at != 0.0 && !msg_at.is_nan() {
        let latest_at = js_max(
            first_at,
            js_min(input.now, js_num_or(input.last_incoming_at, first_at)),
        );
        compute_message_merge_delay(MessageMergeDelayInput {
            now_ms: input.now,
            first_message_at: first_at,
            wait_ms: input.merge_wait_ms,
            max_wait_ms: input.merge_max_wait_ms,
            deadline_at: latest_at + input.merge_wait_ms,
        })
        .delay_ms
    } else if use_merge && warm_fast {
        3500.0
    } else if use_merge {
        input.merge_wait_ms
    } else {
        input.batch_ms
    };
    WakeSchedulePlan {
        delay_ms,
        first_at,
        deadline_at,
    }
}

/// Computes the update plan when a pending wake timer is already armed.
pub fn plan_pending_wake(input: &PendingWakeInput) -> PendingWakePlan {
    let replace = input.priority > input.current_priority
        || (input.priority == input.current_priority && input.seq > input.pending_seq);
    let no_deadline = input.deadline_at == 0.0 || input.deadline_at.is_nan();
    if input.direct && no_deadline {
        let deadline_at = js_min(input.due_at, input.now + input.direct_ms);
        let delay = compute_message_merge_delay(MessageMergeDelayInput {
            now_ms: input.now,
            first_message_at: 0.0,
            wait_ms: input.direct_ms,
            max_wait_ms: DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
            deadline_at,
        });
        PendingWakePlan {
            replace,
            deadline_at,
            arm_delay_ms: Some(delay.delay_ms),
        }
    } else {
        PendingWakePlan {
            replace,
            deadline_at: input.deadline_at,
            arm_delay_ms: None,
        }
    }
}
