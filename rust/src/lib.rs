//! Pure text ranking and local semantic features.
pub mod affection;
pub mod compact;
pub mod direct;
pub mod fusion;
pub mod hybrid;
pub mod mux;
pub mod outcome;
pub mod pending;
pub mod prompt;
pub mod receipt;
pub mod schedule;
pub mod semantic;
pub mod silence;
pub mod snapshot;
pub mod text;
pub mod trigger;
pub mod turn;
pub mod usage;
pub mod wake;
use std::collections::HashMap;

const STOP_CHARS: &[char] = &[
    '的', '了', '是', '在', '我', '你', '他', '她', '它', '们', '这', '那', '和', '与', '或', '就',
    '都', '也', '很', '啊', '呢', '吧', '吗', '哦', '哈', '呀', '啦', '呗', '嘛', '噢', '嗯', '唉',
    '喂', '嘿', '有', '没', '不', '要', '去', '来', '说', '看', '把', '被', '给', '让', '个', '人',
];
const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "have", "not", "you",
];

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}')
}

fn visit_tokens<'a>(low: &'a str, mut emit: impl FnMut(&'a str)) {
    // ASCII tokens precede all CJK tokens, including at the query cutoff.
    for word in low.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if word.len() >= 2 && !STOP_WORDS.contains(&word) {
            emit(word);
        }
    }
    // Every character matched by is_cjk occupies three UTF-8 bytes and one JS code unit.
    const CJK_BYTES: usize = 3;
    for run in low.split(|c| !is_cjk(c)).filter(|s| !s.is_empty()) {
        let mut prev_stop = false;
        for (i, c) in run.char_indices() {
            let stop = STOP_CHARS.contains(&c);
            if i > 0 && !(prev_stop && stop) {
                emit(&run[i - CJK_BYTES..i + CJK_BYTES]);
            }
            prev_stop = stop;
        }
        if run.len() <= 4 * CJK_BYTES {
            for (i, c) in run.char_indices() {
                if !STOP_CHARS.contains(&c) {
                    emit(&run[i..i + CJK_BYTES]);
                }
            }
        }
    }
}

pub fn tokenize_multilingual(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    visit_tokens(&text.to_lowercase(), |t| tokens.push(t.to_owned()));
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
    let query = query.to_lowercase();
    visit_tokens(&query, |token| {
        let next = columns.len();
        if next < 64 {
            columns.entry(token).or_insert(next);
        }
    });
    let width = columns.len();
    if width == 0 {
        return vec![];
    }

    // A shared final byte is necessary for equality. Hash only possible matches.
    let last_byte = |token: &str| token.as_bytes()[token.len() - 1] as usize;
    let mut endings = [false; 256];
    for token in columns.keys() {
        endings[last_byte(token)] = true;
    }

    let mut df = vec![0usize; width];
    let mut counts = vec![0usize; docs.len() * width];
    let mut lengths = Vec::with_capacity(docs.len());
    let mut total = 0usize;
    for (doc, row) in docs.iter().zip(counts.chunks_exact_mut(width)) {
        let mut len = 0usize;
        visit_tokens(&doc.to_lowercase(), |token| {
            len += 1;
            if !endings[last_byte(token)] {
                return;
            }
            if let Some(&i) = columns.get(token) {
                if row[i] == 0 {
                    df[i] += 1;
                }
                row[i] += 1;
            }
        });
        total += len;
        lengths.push(len);
    }

    let n = docs.len() as f64;
    let avg = (total as f64 / n).max(1.0);
    let norm = (width as f64).sqrt();
    let idf: Vec<_> = df
        .into_iter()
        .map(|freq| {
            let f = freq as f64;
            (1.0 + (n - f + 0.5) / (f + 0.5)).ln()
        })
        .collect();
    let mut hits = Vec::new();
    for (index, (len, row)) in lengths
        .into_iter()
        .zip(counts.chunks_exact(width))
        .enumerate()
    {
        let dl = len.max(1) as f64;
        let mut raw = 0.0;
        for (&count, weight) in row.iter().zip(&idf) {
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
