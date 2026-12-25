//! Pure budget limits and prior-context candidate filtering for wake snapshots.
use std::collections::HashSet;

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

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

pub struct RecentCandidate {
    pub index: usize,
    pub is_older: bool,
    pub seq: Option<f64>,
    pub message_id: Option<String>,
    pub reply_to_message_id: Option<String>,
}

pub struct RecentSelectionState {
    pub cursor: usize,
    pub accepted_count: u32,
    pub older_count: u32,
    pub cold: bool,
    pub recent_limit: u32,
    pub seen_seqs: Vec<f64>,
    pub seen_ids: Vec<String>,
}

pub struct RecentStepResult {
    pub candidate_index: Option<usize>,
    pub state: RecentSelectionState,
}

fn js_round(x: f64) -> f64 {
    if x.fract() == -0.5 {
        x.ceil()
    } else {
        x.round()
    }
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a >= b {
        a
    } else {
        b
    }
}

fn is_safe_integer(v: f64) -> bool {
    v.is_finite() && v.fract() == 0.0 && v.abs() <= MAX_SAFE_INTEGER
}

fn safe_seq(v: Option<f64>) -> Option<i64> {
    v.filter(|&x| is_safe_integer(x)).map(|x| x as i64)
}

fn bounded(value: Option<f64>, fallback: u32, min: u32, max: u32) -> u32 {
    match value {
        None => fallback,
        Some(v) if v.is_finite() => {
            let rounded = js_round(v);
            if rounded <= min as f64 {
                min
            } else if rounded >= max as f64 {
                max
            } else {
                rounded as u32
            }
        }
        Some(_) => fallback,
    }
}

fn bounded_min(value: Option<f64>, fallback: u32, min: u32, max: u32) -> u32 {
    match value {
        Some(n) if n.is_finite() && n >= min as f64 => {
            let rounded = js_round(n);
            if rounded >= max as f64 {
                max
            } else {
                rounded as u32
            }
        }
        _ => fallback,
    }
}

fn last_self_sent_at_ms(
    last_self_sent_at: f64,
    last_ai_reply_at: f64,
    recent_self_times: &[f64],
) -> f64 {
    let last = js_max(last_self_sent_at, last_ai_reply_at);
    if last > 0.0 {
        return last;
    }
    for &t in recent_self_times.iter().rev() {
        if t.is_finite() && t > 0.0 {
            return t;
        }
    }
    0.0
}

fn msg_age_ms(time: Option<f64>, now: f64) -> f64 {
    match time {
        Some(t) if t.is_finite() && t > 0.0 => {
            let diff = now - t;
            if diff.is_nan() {
                f64::NAN
            } else if diff > 0.0 {
                diff
            } else {
                0.0
            }
        }
        _ => f64::INFINITY,
    }
}

pub fn plan_wake_snapshot(input: &SnapshotPlanInput) -> SnapshotPlan {
    let enabled = input.inline_wake_messages != Some(false)
        && (input.can_read_unread || input.can_read_recent);
    let max_chars = bounded(input.wake_max_chars, 6000, 500, 20000);
    let max_unread = bounded(input.wake_message_limit, 12, 1, 100);
    let max_recent = if input.include_recent {
        bounded(input.wake_recent_limit, 4, 0, 20)
    } else {
        0
    };
    let chat_min = bounded_min(input.stale_chat_minutes, 10, 1, 600);
    let silent_min = chat_min.max(bounded_min(input.stale_silent_minutes, 120, 5, 2880));
    let chat_ms = chat_min as f64 * 60_000.0;
    let silent_ms = silent_min as f64 * 60_000.0;

    let last_self = last_self_sent_at_ms(
        input.last_self_sent_at,
        input.last_ai_reply_at,
        &input.recent_self_times,
    );
    let last_focus = js_max(last_self, input.focus_at);
    let warm_window_ms = input.speaker_warm_window_ms.unwrap_or(300_000.0);
    let cold = input.has_focus && (input.now - last_focus) >= warm_window_ms;
    let should_read_recent = input.can_read_recent && (cold || max_recent > 0);
    let recent_limit = if cold { 6 } else { max_recent };
    let is_group = input.key.starts_with("group:");

    SnapshotPlan {
        enabled,
        max_chars,
        max_unread,
        max_recent,
        cold,
        should_read_recent,
        recent_limit,
        chat_ms,
        silent_ms,
        is_group,
    }
}

pub fn filter_recent_candidates(input: &RecentFilterInput) -> Vec<RecentCandidate> {
    let seen_seqs: HashSet<i64> = input
        .initial_seen_seqs
        .iter()
        .copied()
        .filter(|&s| is_safe_integer(s))
        .map(|s| s as i64)
        .collect();
    let seen_ids: HashSet<&str> = input.initial_seen_ids.iter().map(String::as_str).collect();

    let mut out = Vec::new();
    for (index, m) in input.recent_messages.iter().enumerate().rev() {
        if !m.present || m.already_shown {
            continue;
        }
        let seq = safe_seq(m.seq);
        if let Some(s) = seq {
            if seen_seqs.contains(&s) {
                continue;
            }
        }
        if let Some(ref mid) = m.message_id {
            if seen_ids.contains(mid.as_str()) {
                continue;
            }
        }
        let is_older = if input.cold {
            let matches_focus = input.focus_id.as_deref().is_some_and(|fid| {
                m.user_id.as_deref() == Some(fid) || m.related_speaker_id.as_deref() == Some(fid)
            });
            if !matches_focus {
                continue;
            }
            let age = msg_age_ms(m.time, input.now);
            if age > input.silent_ms {
                continue;
            }
            age > input.chat_ms
        } else {
            false
        };
        out.push(RecentCandidate {
            index,
            is_older,
            seq: seq.map(|s| s as f64),
            message_id: m.message_id.clone(),
            reply_to_message_id: m.reply_to_message_id.clone(),
        });
    }
    out
}

pub fn step_recent_selection(
    candidates: &[RecentCandidate],
    mut state: RecentSelectionState,
) -> RecentStepResult {
    if state.accepted_count >= state.recent_limit {
        return RecentStepResult {
            candidate_index: None,
            state,
        };
    }
    let found = {
        let seen_seqs: HashSet<i64> = state
            .seen_seqs
            .iter()
            .copied()
            .filter(|&s| is_safe_integer(s))
            .map(|s| s as i64)
            .collect();
        let seen_ids: HashSet<&str> = state.seen_ids.iter().map(String::as_str).collect();
        let mut hit = None;
        while state.cursor < candidates.len() {
            let candidate_index = state.cursor;
            state.cursor += 1;
            let cand = &candidates[candidate_index];
            if state.cold && cand.is_older && state.older_count >= 2 {
                continue;
            }
            if let Some(s) = safe_seq(cand.seq) {
                if seen_seqs.contains(&s) {
                    continue;
                }
            }
            if let Some(ref mid) = cand.message_id {
                if seen_ids.contains(mid.as_str()) {
                    continue;
                }
            }
            hit = Some(candidate_index);
            break;
        }
        hit
    };
    RecentStepResult {
        candidate_index: found,
        state,
    }
}

pub fn commit_recent_selection(
    cand: &RecentCandidate,
    mut state: RecentSelectionState,
) -> RecentSelectionState {
    state.accepted_count += 1;
    if state.cold && cand.is_older {
        state.older_count += 1;
    }
    if let Some(s) = safe_seq(cand.seq) {
        state.seen_seqs.push(s as f64);
    }
    if let Some(ref mid) = cand.message_id {
        state.seen_ids.push(mid.clone());
    }
    if let Some(ref rid) = cand.reply_to_message_id {
        state.seen_ids.push(rid.clone());
    }
    state
}
