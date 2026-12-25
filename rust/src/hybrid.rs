//! Hybrid recall over the candidates already authorized by the caller.
use crate::{rank_by_bm25, Options};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub struct Item {
    /// JS object identity. Zero marks values ineligible for unique selection.
    pub key: u32,
    pub pinned: bool,
    pub time: f64,
    pub text: String,
}

pub fn select(items: &[Item], query: &str, limit: f64) -> Vec<usize> {
    let cap = limit.ceil() as usize;
    let recent = |&a: &usize, &b: &usize| {
        items[b]
            .time
            .partial_cmp(&items[a].time)
            .unwrap_or(Ordering::Equal)
    };
    let rank = |pool: &[usize], min_score| {
        let texts: Vec<_> = pool.iter().map(|&i| items[i].text.as_str()).collect();
        rank_by_bm25(
            &texts,
            query,
            Options {
                min_score,
                ..Options::default()
            },
        )
    };
    let mut pool: Vec<_> = (0..items.len()).collect();
    if items.len() as f64 <= limit {
        // The short branch keeps repeated references and sorts all items by relevance first.
        let mut scores = HashMap::new();
        if !query.is_empty() {
            for hit in rank(&pool, 0.05) {
                scores.insert(items[hit.index].key, hit.score);
            }
        }
        let score = |i: usize| scores.get(&items[i].key).copied().unwrap_or(0.0);
        pool.sort_by(|&a, &b| {
            score(b)
                .partial_cmp(&score(a))
                .unwrap_or(Ordering::Equal)
                .then_with(|| items[b].pinned.cmp(&items[a].pinned))
                .then_with(|| recent(&a, &b))
        });
        return pool;
    }

    let mut pinned: Vec<_> = pool.iter().copied().filter(|&i| items[i].pinned).collect();
    pinned.sort_by(recent);
    let mut seen = HashSet::new();
    let unique = |seen: &mut HashSet<u32>, i: usize| items[i].key != 0 && seen.insert(items[i].key);
    let mut chosen: Vec<_> = pinned
        .into_iter()
        .filter(|&i| unique(&mut seen, i))
        .take(cap)
        .collect();
    if chosen.len() == cap {
        return chosen;
    }

    pool.retain(|&i| !seen.contains(&items[i].key));
    if !query.is_empty() {
        let quota = ((limit - chosen.len() as f64) * 0.65).ceil() as usize;
        chosen.extend(
            rank(&pool, 0.08)
                .into_iter()
                .map(|hit| pool[hit.index])
                .filter(|&i| unique(&mut seen, i))
                .take(quota.max(1)),
        );
    }
    if chosen.len() < cap {
        pool.sort_by(recent);
        chosen.extend(
            pool.into_iter()
                .filter(|&i| unique(&mut seen, i))
                .take(cap - chosen.len()),
        );
    }
    chosen
}
