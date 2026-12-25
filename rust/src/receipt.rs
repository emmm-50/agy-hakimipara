//! Unread cursor watermark and model receipt filtering.
use std::collections::HashSet;

pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

fn safe_integer(value: f64) -> Option<i64> {
    if value.is_finite()
        && value.fract() == 0.0
        && value >= -MAX_SAFE_INTEGER
        && value <= MAX_SAFE_INTEGER
    {
        Some(value as i64)
    } else {
        None
    }
}

fn read_through_from_sets(
    seen: &HashSet<i64>,
    unread_seqs: &[f64],
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> i64 {
    let lowest_buffered = unread_seqs
        .iter()
        .filter_map(|&seq| safe_integer(seq).filter(|&s| s > 0))
        .min();
    let last_unread = safe_integer(last_unread_seq).unwrap_or(0);
    let mut through = safe_integer(last_read_through_seq).unwrap_or(0);
    if through < last_unread {
        // Evicted seqs below the lowest buffered positive seq can never be shown again.
        let evict_target = match lowest_buffered {
            Some(lowest) => last_unread.min(lowest - 1),
            None => last_unread,
        };
        if evict_target > through {
            through = evict_target;
        }
        while through < last_unread && seen.contains(&(through + 1)) {
            through += 1;
        }
    }
    through
}

/// Computes the highest contiguous reachable cursor watermark.
pub fn read_through_seq(
    model_seen_seqs: &[f64],
    additional_seqs: &[f64],
    unread_seqs: &[f64],
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> i64 {
    let mut seen: HashSet<i64> = model_seen_seqs
        .iter()
        .filter_map(|&seq| safe_integer(seq))
        .collect();
    for &seq in additional_seqs {
        if let Some(s) = safe_integer(seq).filter(|&s| s > 0) {
            seen.insert(s);
        }
    }
    read_through_from_sets(&seen, unread_seqs, last_unread_seq, last_read_through_seq)
}

pub struct ModelMessagesInput<'a> {
    pub recent_seqs: &'a [f64],
    pub shown_context_seqs: &'a [f64],
    pub message_seqs: &'a [f64],
    pub quoted_recent_seqs: &'a [f64],
    pub unread_seqs: &'a [f64],
    pub model_seen_seqs: &'a [f64],
    pub last_unread_seq: f64,
    pub last_read_through_seq: f64,
}

pub struct ModelMessagesOutput {
    pub shown_context_seqs: Vec<i64>,
    pub model_seen_seqs: Vec<i64>,
    pub read_through_seq: i64,
}

/// Filters context deduplication separately from unread receipts and returns the new watermark.
pub fn note_model_messages(input: ModelMessagesInput<'_>) -> ModelMessagesOutput {
    let recent: HashSet<i64> = input
        .recent_seqs
        .iter()
        .filter_map(|&seq| safe_integer(seq))
        .collect();
    let mut shown_set = HashSet::new();
    let mut shown_context_seqs = Vec::new();
    for &seq in input
        .shown_context_seqs
        .iter()
        .chain(input.message_seqs)
        .chain(input.quoted_recent_seqs)
    {
        if let Some(s) = safe_integer(seq) {
            if recent.contains(&s) && shown_set.insert(s) {
                shown_context_seqs.push(s);
            }
        }
    }

    let unread: HashSet<i64> = input
        .unread_seqs
        .iter()
        .filter_map(|&seq| safe_integer(seq))
        .collect();
    let mut seen_set = HashSet::new();
    let mut model_seen_seqs = Vec::new();
    for &seq in input.model_seen_seqs {
        if let Some(s) = safe_integer(seq) {
            if unread.contains(&s) && seen_set.insert(s) {
                model_seen_seqs.push(s);
            }
        }
    }
    for &seq in input.message_seqs {
        if let Some(s) = safe_integer(seq) {
            if s > 0 && unread.contains(&s) && seen_set.insert(s) {
                model_seen_seqs.push(s);
            }
        }
    }

    let read_through_seq = read_through_from_sets(
        &seen_set,
        input.unread_seqs,
        input.last_unread_seq,
        input.last_read_through_seq,
    );
    ModelMessagesOutput {
        shown_context_seqs,
        model_seen_seqs,
        read_through_seq,
    }
}

/// Validates a requested cursor against safe-integer, non-negative, and watermark bounds.
pub fn requested_read_through_seq(
    seq: f64,
    is_agent: bool,
    model_seen_seqs: &[f64],
    unread_seqs: &[f64],
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> Option<i64> {
    let requested = safe_integer(seq)?;
    if requested < 0 {
        return None;
    }
    let last_unread = safe_integer(last_unread_seq).unwrap_or(0);
    let max = if is_agent {
        read_through_seq(
            model_seen_seqs,
            &[],
            unread_seqs,
            last_unread_seq,
            last_read_through_seq,
        )
    } else {
        last_unread
    };
    if requested > max || requested > last_unread {
        return None;
    }
    Some(requested)
}

pub struct AcknowledgeOutput {
    pub keep_indices: Vec<u32>,
    pub last_read_through_seq: i64,
    pub removed_count: u32,
}

/// Selects unread indices to retain and computes the updated cursor watermark.
/// `through_seq == None` preserves legacy clear-all behavior for console actions and old presets.
pub fn acknowledge_messages(
    unread_seqs: &[f64],
    through_seq: Option<f64>,
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> AcknowledgeOutput {
    let before = unread_seqs.len();
    let (keep_indices, next_through) = match through_seq {
        None => (Vec::new(), safe_integer(last_unread_seq).unwrap_or(0)),
        Some(raw) => match safe_integer(raw) {
            Some(target) => {
                let keep = unread_seqs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &seq)| match safe_integer(seq) {
                        Some(s) if s <= target => None,
                        _ => Some(i as u32),
                    })
                    .collect();
                let current = safe_integer(last_read_through_seq).unwrap_or(0);
                (keep, current.max(target))
            }
            None => (
                (0..before as u32).collect(),
                safe_integer(last_read_through_seq).unwrap_or(0),
            ),
        },
    };
    let removed_count = (before - keep_indices.len()) as u32;
    AcknowledgeOutput {
        keep_indices,
        last_read_through_seq: next_through,
        removed_count,
    }
}
