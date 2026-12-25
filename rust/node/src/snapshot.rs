use hakimi_bm25::snapshot as core;
use napi_derive::napi;

#[napi(object)]
pub struct SnapshotPlanInput {
    pub inline_wake_messages: Option<bool>,
    pub can_read_unread: bool,
    pub can_read_recent: bool,
    pub include_recent: bool,
    pub wake_max_chars: Option<f64>,
    pub wake_message_limit: Option<f64>,
    pub wake_recent_limit: Option<f64>,
    pub stale_chat_minutes: Option<f64>,
    pub stale_silent_minutes: Option<f64>,
    pub speaker_warm_window_ms: Option<f64>,
    pub has_focus: bool,
    pub now: f64,
    pub last_self_sent_at: f64,
    pub last_ai_reply_at: f64,
    pub focus_at: f64,
    pub recent_self_times: Vec<f64>,
    pub key: String,
}

#[napi(object)]
pub struct SnapshotPlan {
    pub enabled: bool,
    pub max_chars: u32,
    pub max_unread: u32,
    pub max_recent: u32,
    pub cold: bool,
    pub should_read_recent: bool,
    pub recent_limit: u32,
    pub chat_ms: f64,
    pub silent_ms: f64,
    pub is_group: bool,
}

#[napi(object)]
pub struct RecentMessageMeta {
    pub present: bool,
    pub seq: Option<f64>,
    pub already_shown: bool,
    pub message_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub user_id: Option<String>,
    pub related_speaker_id: Option<String>,
    pub time: Option<f64>,
}

#[napi(object)]
pub struct RecentFilterInput {
    pub cold: bool,
    pub focus_id: Option<String>,
    pub now: f64,
    pub chat_ms: f64,
    pub silent_ms: f64,
    pub initial_seen_seqs: Vec<f64>,
    pub initial_seen_ids: Vec<String>,
    pub recent_messages: Vec<RecentMessageMeta>,
}

#[napi(object)]
pub struct RecentCandidate {
    pub index: u32,
    pub is_older: bool,
    pub seq: Option<f64>,
    pub message_id: Option<String>,
    pub reply_to_message_id: Option<String>,
}

#[napi(object)]
pub struct RecentSelectionState {
    pub cursor: u32,
    pub accepted_count: u32,
    pub older_count: u32,
    pub cold: bool,
    pub recent_limit: u32,
    pub seen_seqs: Vec<f64>,
    pub seen_ids: Vec<String>,
}

#[napi(object)]
pub struct RecentStepResult {
    pub candidate_index: Option<u32>,
    pub state: RecentSelectionState,
}

fn to_core_candidate(c: RecentCandidate) -> core::RecentCandidate {
    core::RecentCandidate {
        index: c.index as usize,
        is_older: c.is_older,
        seq: c.seq,
        message_id: c.message_id,
        reply_to_message_id: c.reply_to_message_id,
    }
}

fn from_core_candidate(c: core::RecentCandidate) -> RecentCandidate {
    RecentCandidate {
        index: c.index as u32,
        is_older: c.is_older,
        seq: c.seq,
        message_id: c.message_id,
        reply_to_message_id: c.reply_to_message_id,
    }
}

fn to_core_state(s: RecentSelectionState) -> core::RecentSelectionState {
    core::RecentSelectionState {
        cursor: s.cursor as usize,
        accepted_count: s.accepted_count,
        older_count: s.older_count,
        cold: s.cold,
        recent_limit: s.recent_limit,
        seen_seqs: s.seen_seqs,
        seen_ids: s.seen_ids,
    }
}

fn from_core_state(s: core::RecentSelectionState) -> RecentSelectionState {
    RecentSelectionState {
        cursor: s.cursor as u32,
        accepted_count: s.accepted_count,
        older_count: s.older_count,
        cold: s.cold,
        recent_limit: s.recent_limit,
        seen_seqs: s.seen_seqs,
        seen_ids: s.seen_ids,
    }
}

#[napi]
pub fn plan_wake_snapshot(input: SnapshotPlanInput) -> SnapshotPlan {
    let plan = core::plan_wake_snapshot(&core::SnapshotPlanInput {
        inline_wake_messages: input.inline_wake_messages,
        can_read_unread: input.can_read_unread,
        can_read_recent: input.can_read_recent,
        include_recent: input.include_recent,
        wake_max_chars: input.wake_max_chars,
        wake_message_limit: input.wake_message_limit,
        wake_recent_limit: input.wake_recent_limit,
        stale_chat_minutes: input.stale_chat_minutes,
        stale_silent_minutes: input.stale_silent_minutes,
        speaker_warm_window_ms: input.speaker_warm_window_ms,
        has_focus: input.has_focus,
        now: input.now,
        last_self_sent_at: input.last_self_sent_at,
        last_ai_reply_at: input.last_ai_reply_at,
        focus_at: input.focus_at,
        recent_self_times: input.recent_self_times,
        key: input.key,
    });
    SnapshotPlan {
        enabled: plan.enabled,
        max_chars: plan.max_chars,
        max_unread: plan.max_unread,
        max_recent: plan.max_recent,
        cold: plan.cold,
        should_read_recent: plan.should_read_recent,
        recent_limit: plan.recent_limit,
        chat_ms: plan.chat_ms,
        silent_ms: plan.silent_ms,
        is_group: plan.is_group,
    }
}

#[napi]
pub fn filter_recent_candidates(input: RecentFilterInput) -> Vec<RecentCandidate> {
    let recent_messages = input
        .recent_messages
        .into_iter()
        .map(|m| core::RecentMessageMeta {
            present: m.present,
            seq: m.seq,
            already_shown: m.already_shown,
            message_id: m.message_id,
            reply_to_message_id: m.reply_to_message_id,
            user_id: m.user_id,
            related_speaker_id: m.related_speaker_id,
            time: m.time,
        })
        .collect();
    core::filter_recent_candidates(&core::RecentFilterInput {
        cold: input.cold,
        focus_id: input.focus_id,
        now: input.now,
        chat_ms: input.chat_ms,
        silent_ms: input.silent_ms,
        initial_seen_seqs: input.initial_seen_seqs,
        initial_seen_ids: input.initial_seen_ids,
        recent_messages,
    })
    .into_iter()
    .map(from_core_candidate)
    .collect()
}

#[napi]
pub fn step_recent_selection(
    candidates: Vec<RecentCandidate>,
    state: RecentSelectionState,
) -> RecentStepResult {
    let core_candidates: Vec<_> = candidates.into_iter().map(to_core_candidate).collect();
    let res = core::step_recent_selection(&core_candidates, to_core_state(state));
    RecentStepResult {
        candidate_index: res.candidate_index.map(|i| i as u32),
        state: from_core_state(res.state),
    }
}

#[napi]
pub fn commit_recent_selection(
    candidate: RecentCandidate,
    state: RecentSelectionState,
) -> RecentSelectionState {
    from_core_state(core::commit_recent_selection(
        &to_core_candidate(candidate),
        to_core_state(state),
    ))
}
