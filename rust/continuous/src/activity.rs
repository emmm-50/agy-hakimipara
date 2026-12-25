//! Speaker state for one confirmed reserved2 wake and its turn outcome.
use crate::js::{js_to_number, js_truthy, num_json};
use crate::speaker::policy_streak;
use hakimi_bm25::wake::{record_speaker_silence, DecayUntilUpdate, SilenceActivityInput};
use serde_json::{Map, Value};

fn record_silence(activity: &mut Map<String, Value>, now: f64, streak: f64) {
    let update = record_speaker_silence(
        &SilenceActivityInput {
            has_silent: streak != 0.0,
            silent: streak,
            wake_at: now,
            decay_until: activity
                .get("decayUntil")
                .filter(|v| !v.is_null())
                .map(js_to_number),
        },
        now,
    );
    activity.insert("silent".into(), num_json(update.silent));
    match update.decay_until {
        DecayUntilUpdate::Set(until) => {
            activity.insert("decayUntil".into(), num_json(until));
        }
        DecayUntilUpdate::Delete => {
            activity.remove("decayUntil");
        }
        DecayUntilUpdate::Keep => {}
    }
}

/// Called after delivery, before recording any newly sent messages in st.
/// The caller resolves the group focus and excludes blocked or undelivered wakes.
pub(crate) fn apply(input: &Value, st: &mut Value, turn: &Value) {
    let reason = turn["reason"].as_str().unwrap_or_default();
    let focus = input["focusId"].as_str().filter(|s| !s.is_empty());
    let probability = reason.starts_with("speakerProb:");
    if let Some(id) = focus {
        // Policy needs the previous wakeAt and lastSelfSentAt.
        let streak = probability.then(|| policy_streak(input, st, id));
        let entry = &mut st["speakerActivity"][id];
        if entry.is_null() {
            *entry = Value::Object(Map::new());
        }
        if let Some(activity) = entry.as_object_mut() {
            let now = &input["now"];
            if let Some(streak) = streak {
                activity.insert("silent".into(), num_json(streak));
                if streak == 0.0 {
                    activity.remove("decayUntil");
                }
                activity.insert("wakeAt".into(), now.clone());
                if turn["result"]["direct"]["kind"] == "silent" {
                    record_silence(activity, js_to_number(now), streak);
                }
            } else if reason.starts_with("speakerRelated:") {
                activity.insert("relatedAt".into(), now.clone());
            }
            activity.insert("focusAt".into(), now.clone());
        }
    }

    // A normal turn end clears the transient owner, even for an unrelated wake.
    let outcome = &turn["outcome"];
    st["probabilitySpeaker"] = if probability && outcome.is_null() {
        focus.map_or(Value::Null, Value::from)
    } else {
        Value::Null
    };
    if outcome["turnReplied"] != true {
        return;
    }
    let Some(activities) = st.get_mut("speakerActivity").and_then(Value::as_object_mut) else {
        return;
    };
    if activities.values().any(|a| js_truthy(&a["silent"])) {
        for activity in activities.values_mut().filter_map(Value::as_object_mut) {
            activity.insert("silent".into(), 0.into());
            activity.remove("decayUntil");
        }
    }
}
