//! RRF and MMR over unique items in first-seen order.
use crate::tokenize_multilingual;
use std::collections::HashSet;

pub struct Candidate {
    pub text: String,
    pub decay: f64,
    /// (zero-based position, list weight) for every occurrence, in encounter order.
    pub ranks: Vec<(u32, f64)>,
}

struct Scored {
    index: usize,
    score: f64,
    tokens: HashSet<String>,
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let common = a.intersection(b).count();
    common as f64 / (a.len() + b.len() - common) as f64
}

pub fn jaccard_bigram(a: &str, b: &str) -> f64 {
    let tokens = |text: &str| tokenize_multilingual(text).into_iter().collect();
    jaccard(&tokens(a), &tokens(b))
}

/// Returns original candidate indices. Parameters are normalized by the caller.
pub fn fuse_rrf_and_mmr(items: &[Candidate], limit: usize, k: f64, lambda: f64) -> Vec<usize> {
    let mut remaining = Vec::with_capacity(items.len());
    let mut max_score = 0.0_f64;
    for (index, item) in items.iter().enumerate() {
        if item.decay <= 0.0 {
            continue;
        }
        let mut score = 0.0;
        for &(rank, weight) in &item.ranks {
            score += weight / (k + rank as f64 + 1.0);
        }
        score *= item.decay;
        max_score = max_score.max(score);
        remaining.push(Scored {
            index,
            score,
            tokens: tokenize_multilingual(&item.text).into_iter().collect(),
        });
    }

    let denom = if max_score > 0.0 { max_score } else { 1.0 };
    let mut selected: Vec<Scored> = Vec::new();
    while selected.len() < limit && !remaining.is_empty() {
        let mut best = 0;
        let mut best_score = f64::NEG_INFINITY;
        for (i, candidate) in remaining.iter().enumerate() {
            let relevance = candidate.score / denom;
            let score = if selected.is_empty() {
                relevance
            } else {
                let similarity = selected
                    .iter()
                    .map(|picked| jaccard(&candidate.tokens, &picked.tokens))
                    .fold(0.0, f64::max);
                lambda * relevance - (1.0 - lambda) * similarity
            };
            // Strict comparison and ordered removal preserve the first item on ties.
            if score > best_score {
                best = i;
                best_score = score;
            }
        }
        selected.push(remaining.remove(best));
    }
    selected.into_iter().map(|item| item.index).collect()
}

/// Decay for unpinned facts. Missing timestamps have a separate default weight.
pub fn memory_decay(elapsed_ms: Option<f64>, transient: bool) -> f64 {
    let Some(elapsed_ms) = elapsed_ms else {
        return if transient { 0.5 } else { 0.85 };
    };
    if elapsed_ms.is_nan() {
        return f64::NAN;
    }
    let hours = (elapsed_ms / 3_600_000.0).max(0.0);
    if transient {
        if hours > 36.0 {
            return 0.0;
        }
        0.5_f64.powf(hours / 12.0).max(0.15)
    } else {
        0.5_f64.powf(hours / (45.0 * 24.0)).max(0.35)
    }
}
