use napi_derive::napi;

#[napi(object)]
pub struct WakeScheduleInput {
    pub reason: String,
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

#[napi(object)]
pub struct WakeSchedulePlan {
    pub delay_ms: f64,
    pub first_at: f64,
    pub deadline_at: f64,
}

#[napi(object)]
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

#[napi(object)]
pub struct PendingWakePlan {
    pub replace: bool,
    pub deadline_at: f64,
    pub arm_delay_ms: Option<f64>,
}

#[napi]
pub fn plan_wake_schedule(input: WakeScheduleInput) -> WakeSchedulePlan {
    let plan =
        hakimi_bm25::schedule::plan_wake_schedule(&hakimi_bm25::schedule::WakeScheduleInput {
            reason: input.reason,
            clean_reason: input.clean_reason,
            now: input.now,
            direct: input.direct,
            batch_ms: input.batch_ms,
            direct_ms: input.direct_ms,
            replayed: input.replayed,
            merge_enabled: input.merge_enabled,
            merge_wait_ms: input.merge_wait_ms,
            merge_max_wait_ms: input.merge_max_wait_ms,
            msg_time: input.msg_time,
            has_msg: input.has_msg,
            msg_has_media: input.msg_has_media,
            msg_has_forward: input.msg_has_forward,
            msg_plain_non_empty: input.msg_plain_non_empty,
            msg_unfinished: input.msg_unfinished,
            last_incoming_at: input.last_incoming_at,
            last_sent: input.last_sent,
            warm_ms: input.warm_ms,
        });
    WakeSchedulePlan {
        delay_ms: plan.delay_ms,
        first_at: plan.first_at,
        deadline_at: plan.deadline_at,
    }
}

#[napi]
pub fn plan_pending_wake(input: PendingWakeInput) -> PendingWakePlan {
    let plan = hakimi_bm25::schedule::plan_pending_wake(&hakimi_bm25::schedule::PendingWakeInput {
        seq: input.seq,
        priority: input.priority,
        current_priority: input.current_priority,
        pending_seq: input.pending_seq,
        direct: input.direct,
        deadline_at: input.deadline_at,
        due_at: input.due_at,
        now: input.now,
        direct_ms: input.direct_ms,
    });
    PendingWakePlan {
        replace: plan.replace,
        deadline_at: plan.deadline_at,
        arm_delay_ms: plan.arm_delay_ms,
    }
}
