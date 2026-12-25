use hakimi_bm25::pending::{
    is_directed_wake_reason as core_is_directed_wake_reason,
    is_timer_wake_reason as core_is_timer_wake_reason,
    plan_remember_pending_wake as core_plan_remember_pending_wake,
    select_highest_pending_wake as core_select_highest_pending_wake,
    wake_priority as core_wake_priority, PendingWake,
};
use napi_derive::napi;

#[napi(object)]
pub struct PendingWakeInput {
    pub reason: String,
    pub key: String,
}

#[napi(object)]
pub struct RememberWakeDecision {
    pub appended: bool,
    pub drop_index: i32,
}

#[napi]
pub fn wake_priority(reason: String) -> u32 {
    core_wake_priority(&reason)
}

#[napi]
pub fn is_directed_wake_reason(reason: String) -> bool {
    core_is_directed_wake_reason(&reason)
}

#[napi]
pub fn is_timer_wake_reason(reason: String) -> bool {
    core_is_timer_wake_reason(&reason)
}

#[napi]
pub fn plan_remember_pending_wake(
    existing: Vec<PendingWakeInput>,
    candidate: PendingWakeInput,
) -> RememberWakeDecision {
    let items: Vec<PendingWake> = existing
        .into_iter()
        .map(|item| PendingWake {
            reason: item.reason,
            key: item.key,
        })
        .collect();
    let candidate = PendingWake {
        reason: candidate.reason,
        key: candidate.key,
    };
    let plan = core_plan_remember_pending_wake(&items, &candidate);
    RememberWakeDecision {
        appended: plan.appended,
        drop_index: plan.drop_index.map_or(-1, |idx| idx as i32),
    }
}

#[napi]
pub fn select_highest_pending_wake(reasons: Vec<String>) -> i32 {
    core_select_highest_pending_wake(&reasons).map_or(-1, |idx| idx as i32)
}
