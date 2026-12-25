//! Score rounding, six-stage resolution, and relationship-aware damping.

pub const AFFECTION_MIN: f64 = -20.0;
pub const AFFECTION_MAX: f64 = 100.0;

#[derive(Debug, Clone, Copy)]
pub struct DamperConfig {
    pub max_step_gain: f64,
    pub max_step_drop: f64,
    pub high_damper_threshold: f64,
    pub high_damper_multiplier: f64,
    pub negative_spiral_limit: f64,
    pub negative_spiral_decay: f64,
    pub daily_max_drop: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct DeltaInput {
    pub current_score: f64,
    pub raw_delta: f64,
    pub config: DamperConfig,
    pub daily_negative_count: f64,
    pub daily_negative_drop_used: f64,
    pub is_friendly_banter: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeltaOutput {
    pub raw_delta: f64,
    pub applied_delta: f64,
    pub before_score: f64,
    pub after_score: f64,
    pub before_stage_index: usize,
    pub after_stage_index: usize,
    pub stage_changed: bool,
    pub damped: bool,
    pub damper_notes: Vec<String>,
}

fn normalize_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

pub fn round_affection_score(val: f64) -> f64 {
    if !val.is_finite() {
        return 0.0;
    }
    let clamped = val.clamp(AFFECTION_MIN, AFFECTION_MAX);
    let rounded = crate::js_round(clamped * 10.0) / 10.0;
    normalize_zero(rounded)
}

pub fn resolve_affection_stage_index(raw_score: f64) -> usize {
    let s = round_affection_score(raw_score);
    if s < 0.0 {
        0
    } else if s < 20.0 {
        1
    } else if s < 40.0 {
        2
    } else if s < 60.0 {
        3
    } else if s < 80.0 {
        4
    } else {
        5
    }
}

/// Config must already be normalized by JS `normalizeAffectionConfig`.
pub fn compute_damped_affection_delta(input: DeltaInput) -> DeltaOutput {
    let cfg = input.config;
    let before_score = round_affection_score(input.current_score);
    let before_stage_index = resolve_affection_stage_index(before_score);
    let input_num = input.raw_delta;

    if !input_num.is_finite() || input_num.abs() < 0.05 {
        return DeltaOutput {
            raw_delta: 0.0,
            applied_delta: 0.0,
            before_score,
            after_score: before_score,
            before_stage_index,
            after_stage_index: before_stage_index,
            stage_changed: false,
            damped: false,
            damper_notes: Vec::new(),
        };
    }

    let clamped_raw = if input_num > 0.0 {
        cfg.max_step_gain.min(input_num)
    } else {
        (-cfg.max_step_drop).max(input_num)
    };

    let mut working = clamped_raw;
    let mut damper_notes = Vec::new();
    if (clamped_raw - input_num).abs() >= 0.05 {
        let sign = if clamped_raw > 0.0 { "+" } else { "" };
        let val = normalize_zero(crate::js_round(clamped_raw * 10.0) / 10.0);
        damper_notes.push(format!("单次限幅({}{})", sign, val));
    }

    if working < 0.0 {
        // 1) Friendly banter cap for familiar+ relationships.
        if input.is_friendly_banter && before_score >= 20.0 {
            let cap_banter = if before_score >= 60.0 { 0.0 } else { -0.5 };
            if working < cap_banter {
                working = cap_banter;
                damper_notes.push(
                    if before_score >= 60.0 {
                        "挚友斗嘴免伤(0)"
                    } else {
                        "熟人斗嘴保护(-0.5封顶)"
                    }
                    .to_owned(),
                );
            }
        }

        // 2) Tiered negative damping at high affection.
        if working < 0.0 && before_score >= cfg.high_damper_threshold {
            let mut high_mul = cfg.high_damper_multiplier;
            if before_score >= 80.0 {
                high_mul = (cfg.high_damper_multiplier * 0.5).max(0.15);
            } else if before_score >= 60.0 {
                high_mul = (cfg.high_damper_multiplier * 0.75).max(0.2);
            }
            if high_mul < 0.999 {
                working *= high_mul;
                let mul_display = normalize_zero(crate::js_round(high_mul * 100.0) / 100.0);
                damper_notes.push(format!("高好感阻尼(×{})", mul_display));
            }
        }

        // 3) Same-day negative spiral decay.
        let neg_cnt = if input.daily_negative_count.is_nan() || input.daily_negative_count == 0.0 {
            0.0
        } else {
            input.daily_negative_count.floor().max(0.0)
        };
        if working < 0.0 && neg_cnt >= cfg.negative_spiral_limit {
            let over_steps = neg_cnt - cfg.negative_spiral_limit + 1.0;
            let spiral_mul = cfg.negative_spiral_decay.powf(over_steps).max(0.15);
            working *= spiral_mul;
            let spiral_display = normalize_zero(crate::js_round(spiral_mul * 100.0) / 100.0);
            damper_notes.push(format!("同日连续扣分阻尼(×{})", spiral_display));
        }

        // 4) Daily cumulative max drop cap.
        let used_drop =
            if input.daily_negative_drop_used.is_nan() || input.daily_negative_drop_used == 0.0 {
                0.0
            } else {
                input.daily_negative_drop_used.max(0.0)
            };
        let remain_drop = (cfg.daily_max_drop - used_drop).max(0.0);
        if working < 0.0 && working.abs() > remain_drop {
            working = -remain_drop;
            let daily_max_display = normalize_zero(cfg.daily_max_drop);
            damper_notes.push(format!("单日扣分上限保护(日限-{})", daily_max_display));
        }
    } else if working > 0.0 {
        // Gentle saturation for high-affection gains.
        if before_score >= 80.0 {
            working *= 0.6;
            damper_notes.push("高位升温平缓(×0.6)".to_owned());
        } else if before_score >= 60.0 {
            working *= 0.8;
            damper_notes.push("高位升温平缓(×0.8)".to_owned());
        }
    }

    let after_score = round_affection_score(before_score + working);
    let applied_delta = crate::js_round((after_score - before_score) * 10.0) / 10.0;
    let raw_delta = crate::js_round(input_num * 10.0) / 10.0;
    let after_stage_index = resolve_affection_stage_index(after_score);
    let damped = (applied_delta - raw_delta).abs() >= 0.1;

    DeltaOutput {
        raw_delta,
        applied_delta: normalize_zero(applied_delta),
        before_score,
        after_score,
        before_stage_index,
        after_stage_index,
        stage_changed: before_stage_index != after_stage_index,
        damped,
        damper_notes,
    }
}
