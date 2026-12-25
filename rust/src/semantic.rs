//! Feature accumulation for the local-hash embedding backend.

// JavaScript charCodeAt iterates UTF-16 code units, including both halves of emoji.
fn fnv1a(prefix: &str, token: &str) -> u32 {
    prefix
        .encode_utf16()
        .chain(token.encode_utf16())
        .fold(0x811c9dc5, |hash, unit| {
            (hash ^ u32::from(unit)).wrapping_mul(0x01000193)
        })
}

/// Input has already been lowercased and whitespace-normalized by Node.
/// Returns raw components before JS L2 normalization and six-place rounding.
pub fn local_features(text: &str, dim: usize) -> Vec<f64> {
    let mut values = vec![0.0; dim.clamp(32, 512)];
    let mut add = |prefix: &str, sign: &str, token: &str, weight: f64| {
        let index = fnv1a(prefix, token) as usize % values.len();
        values[index] += if fnv1a(sign, token) & 1 == 1 {
            weight
        } else {
            -weight
        };
    };

    // Greedy ASCII matches of length 2..=20. A final single byte is ignored.
    for mut word in text.split(|c: char| !matches!(c, 'a'..='z' | '0'..='9' | '_' | '+' | '-')) {
        while word.len() >= 2 {
            let (part, rest) = word.split_at(word.len().min(20));
            add("w:", "s:", part, 2.0);
            word = rest;
        }
    }

    // Array.from splits at code points. Preserve per-position accumulation order.
    let chars: Vec<_> = text.chars().filter(|&c| c != ' ').collect();
    for (i, &c) in chars.iter().enumerate() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            add("c1:", "sg1:", &c.to_string(), 0.9);
        }
        if let Some(pair) = chars.get(i..i + 2) {
            add("g2:", "sg2:", &pair.iter().collect::<String>(), 1.6);
        }
        if let Some(triple) = chars.get(i..i + 3) {
            add("g3:", "sg3:", &triple.iter().collect::<String>(), 1.2);
        }
    }
    values
}

/// Cosine for numeric vectors after JavaScript coercion.
pub fn cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let (mut dot, mut norm_a, mut norm_b) = (0.0, 0.0, 0.0);
    for (&x, &y) in a.iter().zip(b) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if !denom.is_finite() || denom <= 0.0 {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0)
}
