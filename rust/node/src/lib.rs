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
