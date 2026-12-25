//! Pure trigger selection, short-keyword boundary matching, and related-speaker alias lookup.

pub struct AtSegment {
    pub exact: String,
    pub normalized: String,
}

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

pub enum PreSpeakerDecision {
    Return {
        reason: Option<String>,
        clear_post_mute: bool,
    },
    CheckSpeaker,
}

pub struct SpeakerAliasEntry {
    pub id: String,
    pub probability: Option<f64>,
    pub aliases: Vec<String>,
}

pub struct RelatedSpeaker {
    pub id: String,
    pub directed: bool,
}

pub enum SpeakerWakeDecision {
    Return(Option<String>),
    TakeChance(String),
}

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

pub enum PostSpeakerDecision {
    Return(Option<String>),
    NeedDirectedAtAi,
    NeedRandom,
}

fn is_js_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_short_ascii_alnum(s: &str) -> bool {
    s.len() <= 4
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn is_ascii_word_pattern(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_js_word_byte)
}

fn contains_ascii_word(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    let mut offset = 0;
    while let Some(rel) = haystack[offset..].find(needle) {
        let start = offset + rel;
        let end = start + n.len();
        let left_ok = start == 0 || !is_js_word_byte(h[start - 1]);
        let right_ok = end == h.len() || !is_js_word_byte(h[end]);
        if left_ok && right_ok {
            return true;
        }
        // needle is pure ASCII, so start + 1 is always a UTF-8 char boundary.
        offset = start + 1;
    }
    false
}

pub fn has_at_all_without_explicit_self(
    at_segments: &[AtSegment],
    effective_self_id: &str,
    fallback_self_id: &str,
) -> bool {
    if at_segments.is_empty() {
        return false;
    }
    let sid = if !effective_self_id.is_empty() {
        effective_self_id
    } else {
        fallback_self_id
    }
    .trim();
    let mut has_all = false;
    let mut has_explicit_self = false;
    for seg in at_segments {
        if seg.normalized == "all" {
            has_all = true;
        } else if !sid.is_empty() && seg.normalized == sid {
            has_explicit_self = true;
        }
    }
    has_all && !has_explicit_self
}

pub fn decide_pre_speaker(input: &PreSpeakerInput) -> PreSpeakerDecision {
    if input.is_private {
        return PreSpeakerDecision::Return {
            reason: Some("private".to_owned()),
            clear_post_mute: false,
        };
    }
    if input.muted {
        return PreSpeakerDecision::Return {
            reason: None,
            clear_post_mute: false,
        };
    }
    if has_at_all_without_explicit_self(
        &input.at_segments,
        &input.effective_self_id,
        &input.fallback_self_id,
    ) {
        return PreSpeakerDecision::Return {
            reason: None,
            clear_post_mute: false,
        };
    }
    let explicit_at_self = input
        .at_segments
        .iter()
        .any(|seg| seg.exact == input.effective_self_id);
    if input.post_mute_wait_explicit_at {
        if explicit_at_self {
            return PreSpeakerDecision::Return {
                reason: Some("atMention".to_owned()),
                clear_post_mute: true,
            };
        }
        return PreSpeakerDecision::Return {
            reason: None,
            clear_post_mute: false,
        };
    }
    if input.at_mention && (explicit_at_self || input.quote_target_is_self) {
        return PreSpeakerDecision::Return {
            reason: Some("atMention".to_owned()),
            clear_post_mute: false,
        };
    }
    let mut lower_cache: Option<String> = None;
    if input.name_mention && !input.self_nickname.is_empty() {
        let lower = lower_cache.get_or_insert_with(|| input.plain_content.to_lowercase());
        let nick = input.self_nickname.to_lowercase();
        if lower.contains(&format!("@{nick}")) || lower.contains(&nick) {
            return PreSpeakerDecision::Return {
                reason: Some("nameMention".to_owned()),
                clear_post_mute: false,
            };
        }
    }
    if !input.keywords.is_empty() {
        let lower = lower_cache.get_or_insert_with(|| input.plain_content.to_lowercase());
        for kw in &input.keywords {
            let kw_lower = kw.to_lowercase();
            if kw_lower.is_empty() {
                continue;
            }
            if is_short_ascii_alnum(&kw_lower) {
                if contains_ascii_word(lower, &kw_lower) {
                    return PreSpeakerDecision::Return {
                        reason: Some(format!("keyword:{kw}")),
                        clear_post_mute: false,
                    };
                }
            } else if lower.contains(&kw_lower) {
                return PreSpeakerDecision::Return {
                    reason: Some(format!("keyword:{kw}")),
                    clear_post_mute: false,
                };
            }
        }
    }
    PreSpeakerDecision::CheckSpeaker
}

pub fn decide_speaker_wake(
    has_related: bool,
    related_directed: bool,
    policy_probability: Option<f64>,
    id: &str,
    label: &str,
) -> SpeakerWakeDecision {
    if policy_probability.is_none() {
        return SpeakerWakeDecision::Return(None);
    }
    let prefix = if has_related {
        "speakerRelated:"
    } else {
        "speakerProb:"
    };
    let display = if !label.is_empty() { label } else { id };
    let reason = format!("{prefix}{display}");
    if related_directed {
        return SpeakerWakeDecision::Return(Some(reason));
    }
    SpeakerWakeDecision::TakeChance(reason)
}

pub fn decide_post_speaker(input: &PostSpeakerInput) -> PostSpeakerDecision {
    if input.any_message {
        return PostSpeakerDecision::Return(Some("anyMessage".to_owned()));
    }
    if input.question {
        match input.directed_at_ai {
            None => return PostSpeakerDecision::NeedDirectedAtAi,
            Some(true) => return PostSpeakerDecision::Return(Some("question".to_owned())),
            Some(false) => {}
        }
    }
    if !input.speaker_id.is_empty() && input.speaker_ids.iter().any(|id| id == &input.speaker_id) {
        let display = if !input.speaker_display.is_empty() {
            &input.speaker_display
        } else {
            &input.speaker_id
        };
        return PostSpeakerDecision::Return(Some(format!("speaker:{display}")));
    }
    if input.probability > 0.0 {
        return match input.random_roll {
            None => PostSpeakerDecision::NeedRandom,
            Some(roll) if roll < input.probability => {
                PostSpeakerDecision::Return(Some("probability".to_owned()))
            }
            Some(_) => PostSpeakerDecision::Return(None),
        };
    }
    PostSpeakerDecision::Return(None)
}

pub fn related_speaker(
    author: &str,
    quoted_user_id: Option<&str>,
    at_ids: &[String],
    text: &str,
    entries: &[SpeakerAliasEntry],
) -> Option<RelatedSpeaker> {
    let eligible: Vec<&SpeakerAliasEntry> = entries
        .iter()
        .filter(|entry| entry.id != author && matches!(entry.probability, Some(prob) if prob > 0.0))
        .collect();
    if let Some(entry) = eligible.iter().find(|entry| {
        quoted_user_id == Some(entry.id.as_str()) || at_ids.iter().any(|qq| qq == &entry.id)
    }) {
        return Some(RelatedSpeaker {
            id: entry.id.clone(),
            directed: true,
        });
    }
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .collect();
    let matched = eligible.iter().find(|entry| {
        entry.aliases.iter().any(|name| {
            if name.is_empty() {
                return false;
            }
            if is_ascii_word_pattern(name) {
                let target = name.to_lowercase();
                words.contains(&target.as_str())
            } else {
                // Non-ASCII-word aliases remain case-sensitive against raw text, matching JS.
                text.contains(name.as_str())
            }
        })
    });
    matched.map(|entry| RelatedSpeaker {
        id: entry.id.clone(),
        directed: false,
    })
}
