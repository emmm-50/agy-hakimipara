mod affection;
mod compact;
mod direct;
mod mux;
mod outcome;
mod pending;
mod prompt;
mod receipt;
mod schedule;
mod silence;
mod snapshot;
mod text;
mod trigger;
mod turn;
mod usage;
mod wake;
use hakimi_bm25::{rank_by_bm25, tokenize_multilingual, Options};
use napi_derive::napi;

#[napi(object)]
pub struct Hit {
    pub index: u32,
    pub score: f64,
}

#[napi]
pub fn has_tokens(query: String) -> bool {
    !tokenize_multilingual(&query).is_empty()
}

#[napi]
pub fn rank_texts(docs: Vec<String>, query: String, k1: f64, b: f64, min_score: f64) -> Vec<Hit> {
    let texts: Vec<_> = docs.iter().map(String::as_str).collect();
    rank_by_bm25(&texts, &query, Options { k1, b, min_score })
        .into_iter()
        .map(|hit| Hit {
            index: hit.index as u32,
            score: hit.score,
        })
        .collect()
}

#[napi(object)]
pub struct FusionItem {
    pub text: String,
    pub decay: f64,
    pub ranks: Vec<(u32, f64)>,
}

#[napi]
pub fn fuse_items(items: Vec<FusionItem>, limit: f64, k: f64, lambda: f64) -> Vec<u32> {
    use hakimi_bm25::fusion::{fuse_rrf_and_mmr, Candidate};
    let candidates: Vec<_> = items
        .into_iter()
        .map(|item| Candidate {
            text: item.text,
            decay: item.decay,
            ranks: item.ranks,
        })
        .collect();
    fuse_rrf_and_mmr(&candidates, limit.ceil() as usize, k, lambda)
        .into_iter()
        .map(|index| index as u32)
        .collect()
}

#[napi]
pub fn local_features(text: String, dim: u32) -> Vec<f64> {
    hakimi_bm25::semantic::local_features(&text, dim as usize)
}

#[napi]
pub fn cosine_similarity(a: Vec<f64>, b: Vec<f64>) -> f64 {
    hakimi_bm25::semantic::cosine_similarity(&a, &b)
}

#[napi]
pub fn tokenize_text(text: String) -> Vec<String> {
    tokenize_multilingual(&text)
}

#[napi]
pub fn jaccard_bigram(a: String, b: String) -> f64 {
    hakimi_bm25::fusion::jaccard_bigram(&a, &b)
}

#[napi]
pub fn select_hybrid(rows: Vec<(u32, bool, f64, String)>, query: String, limit: f64) -> Vec<u32> {
    use hakimi_bm25::hybrid::{select, Item};
    let items: Vec<_> = rows
        .into_iter()
        .map(|(key, pinned, time, text)| Item {
            key,
            pinned,
            time,
            text,
        })
        .collect();
    select(&items, &query, limit)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

#[napi]
pub fn memory_decay(elapsed_ms: Option<f64>, transient: bool) -> f64 {
    hakimi_bm25::fusion::memory_decay(elapsed_ms, transient)
}
