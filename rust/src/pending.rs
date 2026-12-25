//! Busy-time pending wake queue priority, classification, retention, and selection.

pub const MAX_PENDING_WAKES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWake {
    pub reason: String,
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RememberPlan {
    pub appended: bool,
    pub drop_index: Option<usize>,
}

fn reason_base(reason: &str) -> &str {
    reason.split(':').next().unwrap_or("")
}

pub fn wake_priority(reason: &str) -> u32 {
    match reason_base(reason) {
        "private" => 100,
        "bootstrap" | "admin" => 98,
        "fact_check" | "trpg_crit" => 95,
        "atMention" | "poke" => 90,
        "nameMention" => 85,
        "question" => 80,
        "speaker" => 75,
        "keyword" => 60,
        "speakerRelated" => 55,
        "anyMessage" => 50,
        "replyCheck" => 40,
        "timeout" => 30,
        "proactiveCheck" => 20,
        "speakerProb" => 10,
        "probability" => 5,
        _ => 0,
    }
}

pub fn is_directed_wake_reason(reason: &str) -> bool {
    matches!(
        reason_base(reason),
        "private" | "atMention" | "nameMention" | "poke" | "fact_check" | "trpg_crit"
    )
}

pub fn is_timer_wake_reason(reason: &str) -> bool {
    matches!(
        reason_base(reason),
        "timeout" | "replyCheck" | "proactiveCheck" | "bootstrap" | "admin"
    )
}

pub fn plan_remember_pending_wake(
    existing: &[PendingWake],
    candidate: &PendingWake,
) -> RememberPlan {
    if existing.iter().any(|item| item.key == candidate.key) {
        return RememberPlan {
            appended: false,
            drop_index: None,
        };
    }
    if existing.len() < MAX_PENDING_WAKES {
        return RememberPlan {
            appended: true,
            drop_index: None,
        };
    }
    let mut lowest_index = 0usize;
    let mut lowest_priority = u32::MAX;
    for (index, item) in existing
        .iter()
        .chain(std::iter::once(candidate))
        .enumerate()
    {
        let priority = wake_priority(&item.reason);
        if priority < lowest_priority {
            lowest_priority = priority;
            lowest_index = index;
        }
    }
    RememberPlan {
        appended: true,
        drop_index: Some(lowest_index),
    }
}

pub fn select_highest_pending_wake<S: AsRef<str>>(reasons: &[S]) -> Option<usize> {
    let mut best_index = None;
    let mut best_priority = 0u32;
    for (index, reason) in reasons.iter().enumerate() {
        let priority = wake_priority(reason.as_ref());
        if best_index.is_none() || priority > best_priority {
            best_index = Some(index);
            best_priority = priority;
        }
    }
    best_index
}
