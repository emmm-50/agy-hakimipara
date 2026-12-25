use hakimi_bm25::wake::{
    self, DecayUntilUpdate, MessageMergeDelayInput, SilenceActivityInput, SpeakerWakeChanceInput,
    SpeakerWakeChancePlan, SpeakerWakePolicyInput,
};
use napi_derive::napi;

#[napi(object)]
pub struct MessageMergeDefaults {
    pub wait_ms: f64,
    pub max_wait_ms: f64,
}

#[napi]
pub fn message_merge_defaults() -> MessageMergeDefaults {
    MessageMergeDefaults {
        wait_ms: wake::DEFAULT_MESSAGE_MERGE_WAIT_MS,
        max_wait_ms: wake::DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
    }
}

#[napi(object)]
pub struct MessageMergeConfig {
    pub enabled: bool,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
}

#[napi]
pub fn normalize_message_merge_config(
    enabled: bool,
    raw_wait_ms: f64,
    raw_max_wait_ms: f64,
) -> MessageMergeConfig {
    let cfg = wake::normalize_message_merge_config(enabled, raw_wait_ms, raw_max_wait_ms);
    MessageMergeConfig {
        enabled: cfg.enabled,
        wait_ms: cfg.wait_ms,
        max_wait_ms: cfg.max_wait_ms,
    }
}

#[napi]
pub fn should_apply_message_merge(clean_reason: String) -> bool {
    wake::should_apply_message_merge(&clean_reason)
}

#[napi(object)]
pub struct MergeDelayParams {
    pub now_ms: f64,
    pub first_message_at: f64,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
    pub deadline_at: f64,
}

#[napi(object)]
pub struct MergeDelayResult {
    pub delay_ms: f64,
    pub reset: bool,
    pub capped: bool,
}

#[napi]
pub fn compute_message_merge_delay(params: MergeDelayParams) -> MergeDelayResult {
    let res = wake::compute_message_merge_delay(MessageMergeDelayInput {
        now_ms: params.now_ms,
        first_message_at: params.first_message_at,
        wait_ms: params.wait_ms,
        max_wait_ms: params.max_wait_ms,
        deadline_at: params.deadline_at,
    });
    MergeDelayResult {
        delay_ms: res.delay_ms,
        reset: res.reset,
        capped: res.capped,
    }
}

#[napi(object)]
pub struct WakeChanceParams {
    pub probability: f64,
    pub has_batch: bool,
    pub batch_start: f64,
    pub batch_until: f64,
    pub has_pending_wake_timer: bool,
    pub now: f64,
    pub wait_ms: f64,
    pub max_wait_ms: f64,
}

#[napi(object)]
pub struct WakeChancePlan {
    pub action: String,
    pub start: f64,
    pub until: f64,
    pub threshold: f64,
}

#[napi]
pub fn plan_speaker_wake_chance(params: WakeChanceParams) -> WakeChancePlan {
    match wake::plan_speaker_wake_chance(SpeakerWakeChanceInput {
        probability: params.probability,
        has_batch: params.has_batch,
        batch_start: params.batch_start,
        batch_until: params.batch_until,
        has_pending_wake_timer: params.has_pending_wake_timer,
        now: params.now,
        wait_ms: params.wait_ms,
        max_wait_ms: params.max_wait_ms,
    }) {
        SpeakerWakeChancePlan::Skip => WakeChancePlan {
            action: "skip".to_owned(),
            start: 0.0,
            until: 0.0,
            threshold: 0.0,
        },
        SpeakerWakeChancePlan::Extend { until } => WakeChancePlan {
            action: "extend".to_owned(),
            start: 0.0,
            until,
            threshold: 0.0,
        },
        SpeakerWakeChancePlan::Draw {
            start,
            until,
            threshold,
        } => WakeChancePlan {
            action: "draw".to_owned(),
            start,
            until,
            threshold,
        },
    }
}

#[napi(object)]
pub struct SilenceActivityParams {
    pub has_silent: bool,
    pub silent: f64,
    pub wake_at: f64,
    pub decay_until: Option<f64>,
}

#[napi(object)]
pub struct RecordSilenceResult {
    pub silent: f64,
    pub decay_action: String,
    pub decay_until: f64,
}

#[napi]
pub fn record_speaker_silence(activity: SilenceActivityParams, now: f64) -> RecordSilenceResult {
    let outcome = wake::record_speaker_silence(
        &SilenceActivityInput {
            has_silent: activity.has_silent,
            silent: activity.silent,
            wake_at: activity.wake_at,
            decay_until: activity.decay_until,
        },
        now,
    );
    match outcome.decay_until {
        DecayUntilUpdate::Keep => RecordSilenceResult {
            silent: outcome.silent,
            decay_action: "keep".to_owned(),
            decay_until: 0.0,
        },
        DecayUntilUpdate::Set(until) => RecordSilenceResult {
            silent: outcome.silent,
            decay_action: "set".to_owned(),
            decay_until: until,
        },
        DecayUntilUpdate::Delete => RecordSilenceResult {
            silent: outcome.silent,
            decay_action: "delete".to_owned(),
            decay_until: 0.0,
        },
    }
}

#[napi(object)]
pub struct WakePolicyParams {
    pub base_probability: f64,
    pub related_probability: Option<f64>,
    pub related_cold_probability: Option<f64>,
    pub cold_probability_for_speaker: Option<f64>,
    pub cold_probability_default: Option<f64>,
    pub warm_window_ms: f64,
    pub cooldown_ms: Option<f64>,
    pub cold_cooldown_ms: Option<f64>,
    pub activity_related_at: f64,
    pub activity_wake_at: f64,
    pub activity_has_silent: bool,
    pub activity_silent: f64,
    pub activity_decay_until: Option<f64>,
    pub last_sent: f64,
    pub now: f64,
    pub related: bool,
    pub warm_at: f64,
}

#[napi(object)]
pub struct WakePolicyResult {
    pub probability: f64,
    pub streak: f64,
    pub warm: bool,
}

#[napi]
pub fn speaker_wake_policy(params: WakePolicyParams) -> Option<WakePolicyResult> {
    wake::speaker_wake_policy(&SpeakerWakePolicyInput {
        base_probability: params.base_probability,
        related_probability: params.related_probability,
        related_cold_probability: params.related_cold_probability,
        cold_probability_for_speaker: params.cold_probability_for_speaker,
        cold_probability_default: params.cold_probability_default,
        warm_window_ms: params.warm_window_ms,
        cooldown_ms: params.cooldown_ms,
        cold_cooldown_ms: params.cold_cooldown_ms,
        activity_related_at: params.activity_related_at,
        activity_silence: SilenceActivityInput {
            has_silent: params.activity_has_silent,
            silent: params.activity_silent,
            wake_at: params.activity_wake_at,
            decay_until: params.activity_decay_until,
        },
        last_sent: params.last_sent,
        now: params.now,
        related: params.related,
        warm_at: params.warm_at,
    })
    .map(|res| WakePolicyResult {
        probability: res.probability,
        streak: res.streak,
        warm: res.warm,
    })
}
