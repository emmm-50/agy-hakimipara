use hakimi_bm25::trigger::{
    decide_post_speaker as core_decide_post_speaker, decide_pre_speaker as core_decide_pre_speaker,
    decide_speaker_wake as core_decide_speaker_wake, related_speaker as core_related_speaker,
    AtSegment as CoreAtSegment, PostSpeakerDecision, PostSpeakerInput as CorePostSpeakerInput,
    PreSpeakerDecision, PreSpeakerInput as CorePreSpeakerInput,
    SpeakerAliasEntry as CoreSpeakerAliasEntry, SpeakerWakeDecision,
};
use napi_derive::napi;

#[napi(object)]
pub struct AtSegment {
    pub exact: String,
    pub normalized: String,
}

#[napi(object)]
pub struct PreSpeakerInput {
    pub is_private: bool,
    pub muted: bool,
    pub effective_self_id: String,
    pub fallback_self_id: String,
    pub at_segments: Vec<AtSegment>,
    pub post_mute_wait_explicit_at: bool,
    pub at_mention: bool,
    pub quote_target_is_self: bool,
    pub name_mention: bool,
    pub self_nickname: String,
    pub plain_content: String,
    pub keywords: Vec<String>,
}

#[napi(object)]
pub struct PreSpeakerResult {
    pub action: String,
    pub reason: Option<String>,
    pub clear_post_mute: bool,
}

#[napi(object)]
pub struct SpeakerAliasEntry {
    pub id: String,
    pub probability: Option<f64>,
    pub aliases: Vec<String>,
}

#[napi(object)]
pub struct RelatedSpeaker {
    pub id: String,
    pub directed: bool,
}

#[napi(object)]
pub struct SpeakerWakeResult {
    pub action: String,
    pub reason: Option<String>,
}

#[napi(object)]
pub struct PostSpeakerInput {
    pub any_message: bool,
    pub question: bool,
    pub directed_at_ai: Option<bool>,
    pub speaker_id: String,
    pub speaker_ids: Vec<String>,
    pub speaker_display: String,
    pub probability: f64,
    pub random_roll: Option<f64>,
}

#[napi(object)]
pub struct PostSpeakerResult {
    pub action: String,
    pub reason: Option<String>,
}

#[napi]
pub fn decide_pre_speaker(input: PreSpeakerInput) -> PreSpeakerResult {
    let core_input = CorePreSpeakerInput {
        is_private: input.is_private,
        muted: input.muted,
        effective_self_id: input.effective_self_id,
        fallback_self_id: input.fallback_self_id,
        at_segments: input
            .at_segments
            .into_iter()
            .map(|seg| CoreAtSegment {
                exact: seg.exact,
                normalized: seg.normalized,
            })
            .collect(),
        post_mute_wait_explicit_at: input.post_mute_wait_explicit_at,
        at_mention: input.at_mention,
        quote_target_is_self: input.quote_target_is_self,
        name_mention: input.name_mention,
        self_nickname: input.self_nickname,
        plain_content: input.plain_content,
        keywords: input.keywords,
    };
    match core_decide_pre_speaker(&core_input) {
        PreSpeakerDecision::Return {
            reason,
            clear_post_mute,
        } => PreSpeakerResult {
            action: "return".to_owned(),
            reason,
            clear_post_mute,
        },
        PreSpeakerDecision::CheckSpeaker => PreSpeakerResult {
            action: "check_speaker".to_owned(),
            reason: None,
            clear_post_mute: false,
        },
    }
}

#[napi]
pub fn decide_speaker_wake(
    has_related: bool,
    related_directed: bool,
    policy_probability: Option<f64>,
    id: String,
    label: String,
) -> SpeakerWakeResult {
    match core_decide_speaker_wake(
        has_related,
        related_directed,
        policy_probability,
        &id,
        &label,
    ) {
        SpeakerWakeDecision::Return(reason) => SpeakerWakeResult {
            action: "return".to_owned(),
            reason,
        },
        SpeakerWakeDecision::TakeChance(reason) => SpeakerWakeResult {
            action: "take_chance".to_owned(),
            reason: Some(reason),
        },
    }
}

#[napi]
pub fn decide_post_speaker(input: PostSpeakerInput) -> PostSpeakerResult {
    let core_input = CorePostSpeakerInput {
        any_message: input.any_message,
        question: input.question,
        directed_at_ai: input.directed_at_ai,
        speaker_id: input.speaker_id,
        speaker_ids: input.speaker_ids,
        speaker_display: input.speaker_display,
        probability: input.probability,
        random_roll: input.random_roll,
    };
    match core_decide_post_speaker(&core_input) {
        PostSpeakerDecision::Return(reason) => PostSpeakerResult {
            action: "return".to_owned(),
            reason,
        },
        PostSpeakerDecision::NeedDirectedAtAi => PostSpeakerResult {
            action: "need_directed_at_ai".to_owned(),
            reason: None,
        },
        PostSpeakerDecision::NeedRandom => PostSpeakerResult {
            action: "need_random".to_owned(),
            reason: None,
        },
    }
}

#[napi]
pub fn related_speaker(
    author: String,
    quoted_user_id: Option<String>,
    at_ids: Vec<String>,
    text: String,
    entries: Vec<SpeakerAliasEntry>,
) -> Option<RelatedSpeaker> {
    let core_entries: Vec<_> = entries
        .into_iter()
        .map(|entry| CoreSpeakerAliasEntry {
            id: entry.id,
            probability: entry.probability,
            aliases: entry.aliases,
        })
        .collect();
    core_related_speaker(
        &author,
        quoted_user_id.as_deref(),
        &at_ids,
        &text,
        &core_entries,
    )
    .map(|hit| RelatedSpeaker {
        id: hit.id,
        directed: hit.directed,
    })
}
