//! UTF-16 code-unit boundary helpers for QQ message splitting and text truncation.

fn is_high_surrogate(unit: u16) -> bool {
    matches!(unit, 0xd800..=0xdbff)
}

fn is_low_surrogate(unit: u16) -> bool {
    matches!(unit, 0xdc00..=0xdfff)
}

fn is_surrogate_pair(first: u16, second: u16) -> bool {
    is_high_surrogate(first) && is_low_surrogate(second)
}

/// Returns cumulative exclusive UTF-16 code-unit end offsets for `splitForQQ`.
/// Preserves the JS semantics for newline breaks, surrogate pairs, lone surrogates, and `max = 1`.
pub fn split_for_qq_cuts(units: &[u16], max: usize) -> Vec<usize> {
    if units.is_empty() {
        return Vec::new();
    }
    let safe_max = if max >= 1 { max } else { 4000 };
    let mut cuts = Vec::new();
    let mut offset = 0;

    while units.len() - offset > safe_max {
        let rest = &units[offset..];
        let (mut cut, mut eat) = match rest[..safe_max].iter().rposition(|&u| u == 0x000a) {
            Some(pos) if pos > 0 => (pos, 1),
            _ => (safe_max, 0),
        };
        if is_high_surrogate(rest[cut - 1]) {
            cut -= 1;
        }
        if cut == 0 {
            // rest.len() > safe_max >= 1, so both indices are in bounds.
            cut = if is_surrogate_pair(rest[0], rest[1]) {
                2
            } else {
                1
            };
            eat = 0;
        }
        offset += cut + eat;
        cuts.push(offset);
    }

    if offset < units.len() {
        cuts.push(units.len());
    }
    cuts
}

/// Returns the exclusive UTF-16 code-unit end offset for `truncateText`.
pub fn truncate_text_cut(units: &[u16], max: usize) -> usize {
    if max == 0 {
        return 0;
    }
    if units.len() <= max {
        return units.len();
    }
    let mut cut = max;
    if is_high_surrogate(units[cut - 1]) {
        cut -= 1;
    }
    if cut == 0 {
        // units.len() > max >= 1, so both indices are in bounds.
        cut = if is_surrogate_pair(units[0], units[1]) {
            2
        } else {
            1
        };
    }
    cut
}

/// Returns the inclusive UTF-16 code-unit start offset for `truncateTextTail`.
pub fn truncate_text_tail_start(units: &[u16], max: usize) -> usize {
    if max == 0 {
        return units.len();
    }
    if units.len() <= max {
        return 0;
    }
    let mut start = units.len() - max;
    if is_low_surrogate(units[start]) {
        start = if start > 0 && is_high_surrogate(units[start - 1]) {
            start - 1
        } else {
            start + 1
        };
    }
    start
}
