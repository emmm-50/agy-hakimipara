//! Pure text ranking counterpart of src/bm25-search.js.
use std::collections::HashMap;

const STOP_CHARS: &str = "的了是在我你他她它们这那和与或就都也很啊呢吧吗哦哈呀啦呗嘛噢嗯唉喂嘿有没不要去来说看把被给让个人";
const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "have", "not", "you",
];

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}')
}

pub fn tokenize_multilingual(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    // ASCII tokens precede all CJK tokens, including at the query cutoff.
    let mut tokens: Vec<_> = low
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 2 && !STOP_WORDS.contains(w))
        .map(str::to_owned)
        .collect();
    for run in low.split(|c| !is_cjk(c)).filter(|s| !s.is_empty()) {
        // Only BMP ranges match, so each character spans one JS code unit.
        let chars: Vec<_> = run.chars().collect();
        for pair in chars.windows(2) {
            if !pair.iter().all(|&c| STOP_CHARS.contains(c)) {
                tokens.push(pair.iter().collect());
            }
        }
        if chars.len() <= 4 {
            for c in chars {
                if !STOP_CHARS.contains(c) {
                    tokens.push(c.to_string());
                }
            }
        }
    }
    tokens
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub k1: f64,
    pub b: f64,
    pub min_score: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            k1: 1.5,
            b: 0.75,
            min_score: 0.05,
        }
    }
}

#[derive(Debug)]
pub struct Hit {
    pub index: usize,
    pub score: f64,
}

fn js_round(x: f64) -> f64 {
    // Negative halves round towards +infinity, preserving negative zero.
    if x.fract() == -0.5 {
        x.ceil()
    } else {
        x.round()
    }
}

pub fn rank_by_bm25(docs: &[&str], query: &str, options: Options) -> Vec<Hit> {
    if docs.is_empty() {
        return vec![];
    }
    let defaults = Options::default();
    let finite = |x: f64, fallback| if x.is_finite() { x } else { fallback };
    let k1 = finite(options.k1, defaults.k1);
    let b = finite(options.b, defaults.b);
    let min_score = finite(options.min_score, defaults.min_score);

    // Assign columns in first-seen order so floating point sums follow JS Map order.
    let mut columns = HashMap::new();
    for token in tokenize_multilingual(query) {
        let next = columns.len();
        columns.entry(token).or_insert(next);
        if columns.len() == 64 {
            break;
        }
    }
    if columns.is_empty() {
        return vec![];
    }

    let mut df = vec![0usize; columns.len()];
    let mut rows = Vec::with_capacity(docs.len());
    let mut total = 0;
    for doc in docs {
        let tokens = tokenize_multilingual(doc);
        let mut counts = vec![0usize; columns.len()];
        for token in &tokens {
            if let Some(&i) = columns.get(token) {
                if counts[i] == 0 {
                    df[i] += 1;
                }
                counts[i] += 1;
            }
        }
        total += tokens.len();
        rows.push((tokens.len(), counts));
    }

    let n = docs.len() as f64;
    let avg = (total as f64 / n).max(1.0);
    let norm = (columns.len() as f64).sqrt();
    let idf: Vec<_> = df
        .into_iter()
        .map(|freq| {
            let f = freq as f64;
            (1.0 + (n - f + 0.5) / (f + 0.5)).ln()
        })
        .collect();
    let mut hits = Vec::new();
    for (index, (len, counts)) in rows.into_iter().enumerate() {
        let dl = len.max(1) as f64;
        let mut raw = 0.0;
        for (count, weight) in counts.into_iter().zip(&idf) {
            if count > 0 {
                let tf = count as f64;
                let denom = tf + k1 * (1.0 - b + b * (dl / avg));
                raw += weight * ((tf * (k1 + 1.0)) / denom);
            }
        }
        let score = js_round(raw / norm * 10000.0) / 10000.0;
        if score >= min_score {
            hits.push(Hit { index, score });
        }
    }
    // The threshold already excludes NaNs. Stable sort keeps equal scores in input order.
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
    hits
}
