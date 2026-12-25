//! Configured speaker wake selection delegating policy and batching rules to `hakimi_bm25`.
use crate::delay::{last_self_sent_at_ms, merge_config, normal_wake_batch_ms};
use crate::js::{js_to_number, js_to_string, js_truthy, num, num_json, raw_number};
use hakimi_bm25::trigger::{decide_speaker_wake, SpeakerWakeDecision};
use hakimi_bm25::wake::{
    plan_speaker_wake_chance, speaker_wake_policy, SilenceActivityInput, SpeakerWakeChanceInput,
    SpeakerWakeChancePlan, SpeakerWakePolicyInput,
};
use serde_json::{Map, Value};

const DISPLAY_NAME_MAX_LEN: usize = 40;

fn opt_num(value: Option<&Value>) -> Option<f64> {
    match value {
        None | Some(Value::Null) => None,
        Some(v) => Some(js_to_number(v)),
    }
}

fn clone_batch(st: Option<&Value>) -> Value {
    st.and_then(|s| s.get("speakerWakeBatch"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn is_stripped_display_char(c: char) -> bool {
    matches!(
        c,
        '\u{0000}'..='\u{001F}'
            | '\u{007F}'..='\u{009F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFFD}'
    )
}

pub(crate) fn sanitize_display_name(raw: Option<&Value>) -> String {
    let s = match raw {
        None | Some(Value::Null) => return String::new(),
        Some(v) => js_to_string(v),
    };
    let mut out = String::new();
    let mut units = 0usize;
    let mut need_space = false;
    for c in s.chars() {
        if is_stripped_display_char(c) {
            continue;
        }
        if c.is_whitespace() {
            if !out.is_empty() {
                need_space = true;
            }
            continue;
        }
        if need_space {
            if units + 1 > DISPLAY_NAME_MAX_LEN {
                break;
            }
            out.push(' ');
            units += 1;
            need_space = false;
        }
        let u = c.len_utf16();
        if units + u > DISPLAY_NAME_MAX_LEN {
            break;
        }
        out.push(c);
        units += u;
    }
    out
}

pub(crate) fn configured_speaker_probability(
    wake: Option<&Value>,
    speaker_id: &str,
) -> Option<f64> {
    if speaker_id.is_empty() {
        return None;
    }
    let raw = wake?
        .get("speakerProbabilities")?
        .as_object()?
        .get(speaker_id)?;
    let value = js_to_number(raw);
    value.is_finite().then_some(value)
}

fn pick_label_raw<'a>(
    wake: Option<&'a Value>,
    event: Option<&'a Value>,
    id: &str,
) -> Option<&'a Value> {
    let alias = wake
        .and_then(|w| w.get("speakerAliases"))
        .and_then(|m| m.get(id))
        .and_then(|arr| arr.get(0));
    if let Some(v) = alias.filter(|v| js_truthy(v)) {
        return Some(v);
    }
    let sender = event.and_then(|e| e.get("sender"));
    if let Some(v) = sender.and_then(|s| s.get("card")).filter(|v| js_truthy(v)) {
        return Some(v);
    }
    sender
        .and_then(|s| s.get("nickname"))
        .filter(|v| js_truthy(v))
}

pub(crate) fn resolve_policy(
    input: &Value,
    st: &Value,
    id: &str,
    related: bool,
    base_probability: f64,
    trigger_seq: Option<&Value>,
) -> Option<hakimi_bm25::wake::SpeakerWakePolicy> {
    let wake = input.get("wake");
    let now = num(input.get("now"));
    let before_seq = match trigger_seq {
        Some(Value::Null) => 0.0,
        Some(v) => js_to_number(v),
        None => match st.get("lastUnreadSeq") {
            Some(Value::Null) | None => 0.0,
            Some(v) => js_to_number(v),
        },
    };

    let last_sent = last_self_sent_at_ms(st);
    let warm_at = if related {
        last_sent
    } else {
        st.get("recentMessages")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter().rev().find(|m| {
                    m.get("userId").and_then(Value::as_str) == Some(id)
                        && num(m.get("seq")) < before_seq
                        && !m.get("isSelf").is_some_and(js_truthy)
                        && m.get("kind").and_then(Value::as_str) != Some("poke")
                        && !m.get("recalled").is_some_and(js_truthy)
                })
            })
            .map_or(0.0, |m| match m.get("time") {
                None | Some(Value::Null) => 0.0,
                Some(v) => js_to_number(v),
            })
    };

    let activity = st.get("speakerActivity").and_then(|m| m.get(id));
    speaker_wake_policy(&SpeakerWakePolicyInput {
        base_probability,
        related_probability: opt_num(
            wake.and_then(|w| w.get("speakerRelatedProbabilities"))
                .and_then(|m| m.get(id)),
        ),
        related_cold_probability: opt_num(
            wake.and_then(|w| w.get("speakerRelatedColdProbabilities"))
                .and_then(|m| m.get(id)),
        ),
        cold_probability_for_speaker: opt_num(
            wake.and_then(|w| w.get("speakerColdProbabilities"))
                .and_then(|m| m.get(id)),
        ),
        cold_probability_default: opt_num(wake.and_then(|w| w.get("speakerColdProbability"))),
        warm_window_ms: num(wake.and_then(|w| w.get("speakerWarmWindowMs"))),
        cooldown_ms: opt_num(wake.and_then(|w| w.get("speakerCooldownMs"))),
        cold_cooldown_ms: opt_num(wake.and_then(|w| w.get("speakerColdCooldownMs"))),
        activity_related_at: num(activity.and_then(|a| a.get("relatedAt"))),
        activity_silence: SilenceActivityInput {
            has_silent: activity
                .and_then(|a| a.get("silent"))
                .is_some_and(js_truthy),
            silent: num(activity.and_then(|a| a.get("silent"))),
            wake_at: num(activity.and_then(|a| a.get("wakeAt"))),
            decay_until: opt_num(activity.and_then(|a| a.get("decayUntil"))),
        },
        last_sent,
        now,
        related,
        warm_at,
    })
}

pub(crate) fn policy_streak(input: &Value, st: &Value, id: &str) -> f64 {
    configured_speaker_probability(input.get("wake"), id)
        .and_then(|base| resolve_policy(input, st, id, false, base, input.get("triggerSeq")))
        .map_or(0.0, |policy| policy.streak)
}

/// Evaluates a configured speaker wake rule.
///
/// Returns `None` if `id` has no finite entry in `wake.speakerProbabilities`.
/// Returns `Some((reason, next_speaker_wake_batch))` when configured.
pub fn choose(
    input: &Value,
    id: &str,
    related: bool,
    directed: bool,
) -> Option<(Option<String>, Value)> {
    let wake = input.get("wake");
    let base_probability = configured_speaker_probability(wake, id)?;

    let st = input.get("st");
    let now = num(input.get("now"));
    let policy = resolve_policy(
        input,
        &input["st"],
        id,
        related,
        base_probability,
        input.get("triggerSeq"),
    );

    let label = if policy.is_some() {
        sanitize_display_name(pick_label_raw(wake, input.get("event"), id))
    } else {
        String::new()
    };

    let decision = decide_speaker_wake(
        related,
        related && directed,
        policy.map(|p| p.probability),
        id,
        &label,
    );

    let reason = match decision {
        SpeakerWakeDecision::Return(r) => return Some((r, clone_batch(st))),
        SpeakerWakeDecision::TakeChance(r) => r,
    };

    let policy_prob = policy.map_or(f64::NAN, |p| p.probability);
    let merge = merge_config(&input["wake"]);
    let wait_ms = if merge.enabled {
        merge.wait_ms
    } else {
        normal_wake_batch_ms(&input["st"])
    };
    let max_wait_ms = if merge.enabled {
        merge.max_wait_ms
    } else {
        wait_ms
    };

    let batch_ref = st.and_then(|s| s.get("speakerWakeBatch"));
    let has_batch = batch_ref.is_some_and(js_truthy);
    let plan = plan_speaker_wake_chance(SpeakerWakeChanceInput {
        probability: policy_prob,
        has_batch,
        batch_start: if has_batch {
            num(batch_ref.and_then(|b| b.get("start")))
        } else {
            0.0
        },
        batch_until: if has_batch {
            num(batch_ref.and_then(|b| b.get("until")))
        } else {
            0.0
        },
        has_pending_wake_timer: has_batch
            && st
                .and_then(|s| s.get("pendingWakeTimer"))
                .is_some_and(js_truthy),
        now,
        wait_ms,
        max_wait_ms,
    });

    match plan {
        SpeakerWakeChancePlan::Skip => Some((None, clone_batch(st))),
        SpeakerWakeChancePlan::Extend { until } => {
            let mut next_batch = clone_batch(st);
            if let Value::Object(ref mut map) = next_batch {
                map.insert("until".to_owned(), num_json(until));
            }
            Some((None, next_batch))
        }
        SpeakerWakeChancePlan::Draw {
            start,
            until,
            threshold,
        } => {
            let mut map = Map::new();
            map.insert("start".to_owned(), num_json(start));
            map.insert("until".to_owned(), num_json(until));
            let roll = raw_number(input.get("randomRoll"));
            let out_reason = if roll < threshold { Some(reason) } else { None };
            Some((out_reason, Value::Object(map)))
        }
    }
}
