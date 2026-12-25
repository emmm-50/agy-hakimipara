use hakimi_bm25::affection::{
    compute_damped_affection_delta as core_compute_delta,
    resolve_affection_stage_index as core_stage_index, round_affection_score as core_round_score,
    DamperConfig, DeltaInput,
};
use napi_derive::napi;

#[napi(object)]
pub struct AffectionDeltaInput {
    pub current_score: f64,
    pub raw_delta: f64,
    pub max_step_gain: f64,
    pub max_step_drop: f64,
    pub high_damper_threshold: f64,
    pub high_damper_multiplier: f64,
    pub negative_spiral_limit: f64,
    pub negative_spiral_decay: f64,
    pub daily_max_drop: f64,
    pub daily_negative_count: f64,
    pub daily_negative_drop_used: f64,
    pub is_friendly_banter: bool,
}

#[napi(object)]
pub struct AffectionDeltaOutput {
    pub raw_delta: f64,
    pub applied_delta: f64,
    pub before_score: f64,
    pub after_score: f64,
    pub before_stage_index: u32,
    pub after_stage_index: u32,
    pub stage_changed: bool,
    pub damped: bool,
    pub damper_notes: Vec<String>,
}

#[napi]
pub fn round_affection_score(val: f64) -> f64 {
    core_round_score(val)
}

#[napi]
pub fn resolve_affection_stage_index(raw_score: f64) -> u32 {
    core_stage_index(raw_score) as u32
}

#[napi]
pub fn compute_damped_affection_delta(input: AffectionDeltaInput) -> AffectionDeltaOutput {
    let out = core_compute_delta(DeltaInput {
        current_score: input.current_score,
        raw_delta: input.raw_delta,
        config: DamperConfig {
            max_step_gain: input.max_step_gain,
            max_step_drop: input.max_step_drop,
            high_damper_threshold: input.high_damper_threshold,
            high_damper_multiplier: input.high_damper_multiplier,
            negative_spiral_limit: input.negative_spiral_limit,
            negative_spiral_decay: input.negative_spiral_decay,
            daily_max_drop: input.daily_max_drop,
        },
        daily_negative_count: input.daily_negative_count,
        daily_negative_drop_used: input.daily_negative_drop_used,
        is_friendly_banter: input.is_friendly_banter,
    });
    AffectionDeltaOutput {
        raw_delta: out.raw_delta,
        applied_delta: out.applied_delta,
        before_score: out.before_score,
        after_score: out.after_score,
        before_stage_index: out.before_stage_index as u32,
        after_stage_index: out.after_stage_index as u32,
        stage_changed: out.stage_changed,
        damped: out.damped,
        damper_notes: out.damper_notes,
    }
}
