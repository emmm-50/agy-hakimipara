//! Pure wake-trigger routing using existing pre-speaker, speaker, and post-speaker decisions.

use hakimi_bm25::pending::is_directed_wake_reason;
use hakimi_bm25::trigger::{
    decide_post_speaker, decide_pre_speaker, AtSegment, PostSpeakerDecision, PostSpeakerInput,
    PreSpeakerDecision, PreSpeakerInput,
};
use serde_json::Value;

use crate::js::{js_to_number, js_to_string, js_trim, js_truthy};

pub(crate) fn is_direct_wake(
    reason: Option<&str>,
    is_private: bool,
    explicit_at_self: bool,
    quote_target_is_self: bool,
) -> bool {
    let Some(reason) = reason else {
        return false;
    };
    is_private
        || explicit_at_self
        || quote_target_is_self
        || reason.starts_with("keyword:")
        || is_directed_wake_reason(reason)
}

fn current_batch(st: Option<&Value>) -> Value {
    st.and_then(|s| s.get("speakerWakeBatch"))
        .cloned()
        .unwrap_or(Value::Null)
}

pub(crate) fn author(event: Option<&Value>) -> String {
    event
        .and_then(|e| {
            e.get("user_id").filter(|v| !v.is_null()).or_else(|| {
                e.get("sender")
                    .and_then(|s| s.get("user_id"))
                    .filter(|v| !v.is_null())
            })
        })
        .map_or_else(String::new, js_to_string)
}

pub(crate) fn mentions(input: &Value) -> (String, String, Vec<AtSegment>) {
    let event = input.get("event");
    let fallback_self_id = input
        .get("selfUserId")
        .map_or_else(String::new, js_to_string);
    let effective_self_id = match event
        .and_then(|e| e.get("self_id"))
        .filter(|v| !v.is_null())
    {
        Some(v) => js_to_string(v),
        None => fallback_self_id.clone(),
    };
    let at_segments = event
        .and_then(|e| e.get("message"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|seg| seg.get("type").and_then(Value::as_str) == Some("at"))
                .map(|seg| match seg.get("data").and_then(|d| d.get("qq")) {
                    None => AtSegment {
                        exact: "undefined".to_owned(),
                        normalized: String::new(),
                    },
                    Some(Value::Null) => AtSegment {
                        exact: "null".to_owned(),
                        normalized: String::new(),
                    },
                    Some(v) => {
                        let exact = js_to_string(v);
                        let normalized = js_trim(&exact).to_lowercase();
                        AtSegment { exact, normalized }
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    (fallback_self_id, effective_self_id, at_segments)
}

pub fn decide(input: &Value) -> (Option<String>, bool, bool, Value) {
    let st = input.get("st");
    let tr = st
        .and_then(|s| s.get("wakeConfig"))
        .and_then(|w| w.get("triggers"));
    let event = input.get("event");
    let turn = input.get("turn");

    let is_private = input
        .get("key")
        .and_then(Value::as_str)
        .is_some_and(|k| k.starts_with("private:"));
    let (fallback_self_id, effective_self_id, at_segments) = mentions(input);

    let mut post_mute_wait_explicit_at = st
        .and_then(|s| s.get("postMuteWaitExplicitAt"))
        .is_some_and(js_truthy);
    let quote_target_is_self = input.get("quoteTargetIsSelf").is_some_and(js_truthy);
    let self_nickname = match input.get("selfNickname").filter(|v| js_truthy(v)) {
        Some(v) => js_to_string(v),
        None => String::new(),
    };
    let plain_content = turn
        .and_then(|t| t.get("plain"))
        .map_or_else(String::new, js_to_string);
    let keywords = tr
        .and_then(|t| t.get("keywords"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(js_to_string).collect())
        .unwrap_or_default();

    let pre_input = PreSpeakerInput {
        is_private,
        muted: input.get("muted").is_some_and(js_truthy),
        effective_self_id,
        fallback_self_id,
        at_segments,
        post_mute_wait_explicit_at,
        at_mention: tr.and_then(|t| t.get("atMention")).is_some_and(js_truthy),
        quote_target_is_self,
        name_mention: tr.and_then(|t| t.get("nameMention")).is_some_and(js_truthy),
        self_nickname,
        plain_content,
        keywords,
    };
    let explicit_at_self = pre_input
        .at_segments
        .iter()
        .any(|seg| seg.exact == pre_input.effective_self_id);

    if let PreSpeakerDecision::Return {
        reason,
        clear_post_mute,
    } = decide_pre_speaker(&pre_input)
    {
        if clear_post_mute {
            post_mute_wait_explicit_at = false;
        }
        let is_direct = is_direct_wake(
            reason.as_deref(),
            is_private,
            explicit_at_self,
            quote_target_is_self,
        );
        return (
            reason,
            is_direct,
            post_mute_wait_explicit_at,
            current_batch(st),
        );
    }

    let speaker_id = author(event);
    let related = input.get("related").filter(|v| js_truthy(v));
    let has_related = related.is_some();
    let related_directed = related
        .and_then(|r| r.get("directed"))
        .is_some_and(js_truthy);
    let target_id = match related.and_then(|r| r.get("id")).filter(|v| !v.is_null()) {
        Some(v) => js_to_string(v),
        None => speaker_id.clone(),
    };

    if let Some((reason, speaker_wake_batch)) =
        crate::speaker::choose(input, &target_id, has_related, related_directed)
    {
        let is_direct = is_direct_wake(
            reason.as_deref(),
            is_private,
            explicit_at_self,
            quote_target_is_self,
        );
        return (
            reason,
            is_direct,
            post_mute_wait_explicit_at,
            speaker_wake_batch,
        );
    }

    let speaker_ids: Vec<String> = tr
        .and_then(|t| t.get("speakerIds"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(js_to_string).collect())
        .unwrap_or_default();
    let speaker_display = if speaker_ids.is_empty() {
        String::new()
    } else {
        let raw = event.and_then(|e| e.get("sender")).and_then(|s| {
            s.get("card")
                .filter(|v| js_truthy(v))
                .or_else(|| s.get("nickname").filter(|v| js_truthy(v)))
        });
        crate::speaker::sanitize_display_name(raw)
    };
    let mut post_input = PostSpeakerInput {
        any_message: tr.and_then(|t| t.get("anyMessage")).is_some_and(js_truthy),
        question: tr.and_then(|t| t.get("question")).is_some_and(js_truthy),
        directed_at_ai: turn.and_then(|t| t.get("directedAtAi")).map(js_truthy),
        speaker_id,
        speaker_ids,
        speaker_display,
        probability: tr
            .and_then(|t| t.get("probability"))
            .map_or(f64::NAN, js_to_number),
        random_roll: input
            .get("randomRoll")
            .and_then(Value::as_f64)
            .filter(|r| r.is_finite()),
    };
    let mut decision = decide_post_speaker(&post_input);
    if matches!(decision, PostSpeakerDecision::NeedDirectedAtAi) {
        post_input.directed_at_ai = Some(crate::address::directed_at_ai(&pre_input.plain_content));
        decision = decide_post_speaker(&post_input);
    }
    let reason = match decision {
        PostSpeakerDecision::Return(reason) => reason,
        PostSpeakerDecision::NeedDirectedAtAi | PostSpeakerDecision::NeedRandom => None,
    };
    let is_direct = is_direct_wake(
        reason.as_deref(),
        is_private,
        explicit_at_self,
        quote_target_is_self,
    );
    (
        reason,
        is_direct,
        post_mute_wait_explicit_at,
        current_batch(st),
    )
}
