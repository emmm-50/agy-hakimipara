//! Pure wake-scheduling, message-merge debounce, and speaker wake policy logic.
use crate::js_round;

pub const DEFAULT_MESSAGE_MERGE_WAIT_MS: f64 = 2000.0;
pub const DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS: f64 = 10000.0;
pub const SILENCE_WINDOW_MS: f64 = 15.0 * 60_000.0;
pub const SILENCE_BACKOFF_STREAK: f64 = 3.0;

const IMMEDIATE_WAKE_REASONS: &[&str] = &[
    "bootstrap",
    "admin",
    "reminder",
    "proactiveCheck",
    "timeout",
    "replyCheck",
    "fact_check",
    "trpg_crit",
    "group_increase",
];

pub(crate) fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b {
        a
    } else if b < a {
        b
    } else if a == 0.0 && (a.is_sign_negative() || b.is_sign_negative()) {
        -0.0
    } else {
        a
    }
}

pub(crate) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b {
        a
    } else if b > a {
        b
    } else if a == 0.0 && (a.is_sign_positive() || b.is_sign_positive()) {
        0.0
    } else {
        a
    }
}

pub(crate) fn js_num_or(x: f64, fallback: f64) -> f64 {
    if x == 0.0 || x.is_nan() {
        fallback
    } else {
        x
    }
}

fn is_js_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MessageMergeConfig {
    pub enabled: bool,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
}

pub fn normalize_message_merge_config(
    enabled: bool,
    raw_wait_ms: f64,
    raw_max_wait_ms: f64,
) -> MessageMergeConfig {
    let wait_ms = if raw_wait_ms.is_finite() {
        js_min(30_000.0, js_max(500.0, js_round(raw_wait_ms)))
    } else {
        DEFAULT_MESSAGE_MERGE_WAIT_MS
    };
    let min_max_wait = js_max(wait_ms, 1_000.0);
    let max_wait_ms = if raw_max_wait_ms.is_finite() {
        js_min(60_000.0, js_max(min_max_wait, js_round(raw_max_wait_ms)))
    } else {
        js_min(
            60_000.0,
            js_max(min_max_wait, DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS),
        )
    };
    MessageMergeConfig {
        enabled,
        wait_ms,
        max_wait_ms,
    }
}

/// Expects a string already converted and trimmed with JS `String(reason ?? '').trim()`.
pub fn should_apply_message_merge(clean_reason: &str) -> bool {
    if clean_reason.is_empty() {
        return false;
    }
    let bytes = clean_reason.as_bytes();
    for &prefix in IMMEDIATE_WAKE_REASONS {
        if bytes.len() >= prefix.len()
            && bytes[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            && !bytes
                .get(prefix.len())
                .copied()
                .is_some_and(is_js_word_byte)
        {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, Copy)]
pub struct MessageMergeDelayInput {
    pub now_ms: f64,
    pub first_message_at: f64,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
    pub deadline_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MessageMergeDelay {
    pub delay_ms: f64,
    pub reset: bool,
    pub capped: bool,
}

pub fn compute_message_merge_delay(input: MessageMergeDelayInput) -> MessageMergeDelay {
    let clean_wait = js_max(
        500.0,
        js_round(js_num_or(input.wait_ms, DEFAULT_MESSAGE_MERGE_WAIT_MS)),
    );
    let clean_max = js_max(
        clean_wait,
        js_round(js_num_or(
            input.max_wait_ms,
            DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
        )),
    );
    let first_at = js_num_or(input.first_message_at, 0.0);
    let elapsed = if first_at > 0.0 {
        js_max(0.0, input.now_ms - first_at)
    } else {
        0.0
    };
    let remaining_cap = js_max(
        0.0,
        js_min(clean_max - elapsed, input.deadline_at - input.now_ms),
    );
    if remaining_cap <= 50.0 {
        return MessageMergeDelay {
            delay_ms: 0.0,
            reset: false,
            capped: true,
        };
    }
    MessageMergeDelay {
        delay_ms: js_min(clean_wait, remaining_cap),
        reset: true,
        capped: remaining_cap < clean_wait,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpeakerWakeChanceInput {
    pub probability: f64,
    pub has_batch: bool,
    pub batch_start: f64,
    pub batch_until: f64,
    pub has_pending_wake_timer: bool,
    pub now: f64,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpeakerWakeChancePlan {
    Skip,
    Extend {
        until: f64,
    },
    Draw {
        start: f64,
        until: f64,
        threshold: f64,
    },
}

pub fn plan_speaker_wake_chance(input: SpeakerWakeChanceInput) -> SpeakerWakeChancePlan {
    if !(input.probability > 0.0) {
        return SpeakerWakeChancePlan::Skip;
    }
    if input.has_batch && (input.has_pending_wake_timer || input.now < input.batch_until) {
        let until = js_min(
            input.batch_start + input.max_wait_ms,
            input.now + input.wait_ms,
        );
        return SpeakerWakeChancePlan::Extend { until };
    }
    SpeakerWakeChancePlan::Draw {
        start: input.now,
        until: input.now + input.wait_ms,
        threshold: js_min(1.0, input.probability),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SilenceActivityInput {
    pub has_silent: bool,
    pub silent: f64,
    pub wake_at: f64,
    pub decay_until: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecayUntilUpdate {
    Keep,
    Set(f64),
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordSpeakerSilenceOutcome {
    pub silent: f64,
    pub decay_until: DecayUntilUpdate,
}

fn active_silence_streak(activity: &SilenceActivityInput, now: f64) -> f64 {
    if !activity.has_silent {
        return 0.0;
    }
    let until = if activity.silent < SILENCE_BACKOFF_STREAK {
        activity.wake_at + SILENCE_WINDOW_MS
    } else {
        activity
            .decay_until
            .unwrap_or(activity.wake_at + SILENCE_WINDOW_MS)
    };
    if now < until {
        activity.silent
    } else {
        0.0
    }
}

pub fn record_speaker_silence(
    activity: &SilenceActivityInput,
    now: f64,
) -> RecordSpeakerSilenceOutcome {
    let silent = js_min(4.0, active_silence_streak(activity, now) + 1.0);
    let decay_until = if silent == SILENCE_BACKOFF_STREAK {
        DecayUntilUpdate::Set(now + SILENCE_WINDOW_MS)
    } else if silent < SILENCE_BACKOFF_STREAK {
        DecayUntilUpdate::Delete
    } else {
        DecayUntilUpdate::Keep
    };
    RecordSpeakerSilenceOutcome {
        silent,
        decay_until,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpeakerWakePolicyInput {
    pub base_probability: f64,
    pub related_probability: Option<f64>,
    pub related_cold_probability: Option<f64>,
    pub cold_probability_for_speaker: Option<f64>,
    pub cold_probability_default: Option<f64>,
    pub warm_window_ms: f64,
    pub cooldown_ms: Option<f64>,
    pub cold_cooldown_ms: Option<f64>,
    pub activity_related_at: f64,
    pub activity_silence: SilenceActivityInput,
    pub last_sent: f64,
    pub now: f64,
    pub related: bool,
    pub warm_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeakerWakePolicy {
    pub probability: f64,
    pub streak: f64,
    pub warm: bool,
}

pub fn speaker_wake_policy(input: &SpeakerWakePolicyInput) -> Option<SpeakerWakePolicy> {
    let base = input.base_probability;
    if !base.is_finite() || base <= 0.0 {
        return None;
    }
    let warm_ref = js_num_or(
        if input.related {
            input.last_sent
        } else {
            input.warm_at
        },
        0.0,
    );
    let warm = warm_ref > 0.0 && input.now - warm_ref < input.warm_window_ms;
    let normal_cooldown = js_max(0.0, input.cooldown_ms.unwrap_or(90_000.0));
    let warm_prob = if input.related {
        input.related_probability.unwrap_or(base)
    } else {
        base
    };
    let cold = if input.related {
        input
            .related_cold_probability
            .or(input.cold_probability_for_speaker)
            .or(input.cold_probability_default)
            .unwrap_or(warm_prob)
    } else {
        input
            .cold_probability_for_speaker
            .or(input.cold_probability_default)
            .unwrap_or(base)
    };
    let use_cold = !warm && input.warm_window_ms > 0.0;
    let mut probability = js_min(1.0, if use_cold { cold } else { warm_prob });
    let mut cooldown_ms = if use_cold {
        input.cold_cooldown_ms.unwrap_or(normal_cooldown)
    } else {
        normal_cooldown
    };
    let last = js_num_or(
        if input.related {
            input.activity_related_at
        } else {
            input.activity_silence.wake_at
        },
        0.0,
    );
    let streak = if !input.related && last > input.last_sent {
        active_silence_streak(&input.activity_silence, input.now)
    } else {
        0.0
    };
    if streak >= SILENCE_BACKOFF_STREAK {
        probability = js_min(probability, if streak >= 4.0 { 0.20 } else { 0.35 });
        cooldown_ms = js_max(
            cooldown_ms,
            (if streak >= 4.0 { 5.0 } else { 3.0 }) * 60_000.0,
        );
    }
    if !(probability > 0.0) || (last != 0.0 && input.now - last < cooldown_ms) {
        return None;
    }
    Some(SpeakerWakePolicy {
        probability,
        streak,
        warm,
    })
}
