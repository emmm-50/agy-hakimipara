//! Prompt token estimation and per-section audit aggregation.
use std::cmp::Ordering;

fn is_cjk_prompt_char(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{3000}'..='\u{303F}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

fn js_round(x: f64) -> f64 {
    if x.fract() == -0.5 {
        x.ceil()
    } else {
        x.round()
    }
}

fn count_utf16_and_cjk(text: &str) -> (usize, usize) {
    let mut utf16_len = 0usize;
    let mut cjk_count = 0usize;
    for c in text.chars() {
        utf16_len += c.len_utf16();
        if is_cjk_prompt_char(c) {
            cjk_count += 1;
        }
    }
    (utf16_len, cjk_count)
}

fn estimate_tokens_from_counts(utf16_len: usize, cjk_count: usize) -> f64 {
    if utf16_len == 0 {
        return 0.0;
    }
    let other_count = utf16_len.saturating_sub(cjk_count);
    let raw = (cjk_count as f64) / 1.3 + (other_count as f64) / 3.8;
    raw.ceil().max(1.0)
}

/// Estimates token usage for text (CJK ~1.3 UTF-16 chars/token, non-CJK ~3.8 UTF-16 chars/token).
pub fn estimate_prompt_tokens(text: &str) -> u64 {
    let (utf16_len, cjk_count) = count_utf16_and_cjk(text);
    estimate_tokens_from_counts(utf16_len, cjk_count) as u64
}

#[derive(Debug, Clone, Copy)]
pub enum SectionInput<'a> {
    Text(&'a str),
    NumericChars(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionBreakdown {
    pub index: usize,
    pub chars: f64,
    pub tokens: f64,
    pub pct: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopSection {
    pub index: usize,
    pub pct: f64,
    pub tokens: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PromptAuditResult {
    pub total_chars: f64,
    pub total_tokens: f64,
    pub top_section: Option<TopSection>,
    pub breakdown: Vec<SectionBreakdown>,
}

fn measure_section(input: SectionInput<'_>) -> (f64, f64) {
    match input {
        SectionInput::NumericChars(val) if val.is_finite() => {
            let rounded = js_round(val);
            let chars = if rounded > 0.0 { rounded } else { 0.0 };
            let tokens = (chars / 2.2).ceil();
            (chars, tokens)
        }
        SectionInput::NumericChars(_) => (0.0, 0.0),
        SectionInput::Text(text) => {
            let (utf16_len, cjk_count) = count_utf16_and_cjk(text);
            (
                utf16_len as f64,
                estimate_tokens_from_counts(utf16_len, cjk_count),
            )
        }
    }
}

pub fn audit_prompt_sections(sections: &[SectionInput<'_>]) -> PromptAuditResult {
    let mut breakdown = Vec::with_capacity(sections.len());
    let mut total_chars = 0.0_f64;
    let mut total_tokens = 0.0_f64;

    for (index, &input) in sections.iter().enumerate() {
        let (chars, tokens) = measure_section(input);
        total_chars += chars;
        total_tokens += tokens;
        breakdown.push(SectionBreakdown {
            index,
            chars,
            tokens,
            pct: 0.0,
        });
    }

    let mut top: Option<TopSection> = None;
    for item in &mut breakdown {
        item.pct = if total_tokens > 0.0 {
            js_round((item.tokens / total_tokens) * 1000.0) / 10.0
        } else {
            0.0
        };
        let replace = match top {
            None => true,
            Some(best) => item.tokens > best.tokens,
        };
        if replace {
            top = Some(TopSection {
                index: item.index,
                pct: item.pct,
                tokens: item.tokens,
            });
        }
    }

    breakdown.sort_by(|a, b| b.tokens.partial_cmp(&a.tokens).unwrap_or(Ordering::Equal));

    let top_section = top.filter(|item| item.tokens > 0.0);

    PromptAuditResult {
        total_chars,
        total_tokens,
        top_section,
        breakdown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionTotals {
    pub index: usize,
    pub chars: f64,
    pub tokens: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntryTotals {
    pub total_tokens: f64,
    pub sections: Vec<SectionTotals>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AverageSectionBreakdown {
    pub index: usize,
    pub avg_chars: f64,
    pub avg_tokens: f64,
    pub avg_pct: f64,
}

pub fn aggregate_prompt_audit(
    section_count: usize,
    entries: &[AuditEntryTotals],
) -> Vec<AverageSectionBreakdown> {
    if section_count == 0 || entries.is_empty() {
        return Vec::new();
    }

    let mut sum_chars = vec![0.0_f64; section_count];
    let mut sum_tokens = vec![0.0_f64; section_count];
    let mut grand_tokens = 0.0_f64;

    for entry in entries {
        grand_tokens += entry.total_tokens;
        for sec in &entry.sections {
            if sec.index < section_count {
                sum_chars[sec.index] += sec.chars;
                sum_tokens[sec.index] += sec.tokens;
            }
        }
    }

    let count = entries.len() as f64;
    let mut rows: Vec<AverageSectionBreakdown> = (0..section_count)
        .map(|index| AverageSectionBreakdown {
            index,
            avg_chars: js_round(sum_chars[index] / count),
            avg_tokens: js_round(sum_tokens[index] / count),
            avg_pct: if grand_tokens > 0.0 {
                js_round((sum_tokens[index] / grand_tokens) * 1000.0) / 10.0
            } else {
                0.0
            },
        })
        .collect();

    rows.sort_by(|a, b| {
        b.avg_tokens
            .partial_cmp(&a.avg_tokens)
            .unwrap_or(Ordering::Equal)
    });
    rows
}
