use hakimi_bm25::prompt::{
    aggregate_prompt_audit as aggregate_core, audit_prompt_sections as audit_core,
    estimate_prompt_tokens as estimate_core, AuditEntryTotals, SectionInput, SectionTotals,
};
use napi_derive::napi;

#[napi]
pub fn estimate_prompt_tokens(text: String) -> f64 {
    estimate_core(&text) as f64
}

#[napi(object)]
pub struct PromptSectionInput {
    pub is_numeric: bool,
    pub text: String,
    pub numeric_chars: f64,
}

#[napi(object)]
pub struct PromptSectionBreakdown {
    pub index: u32,
    pub chars: f64,
    pub tokens: f64,
    pub pct: f64,
}

#[napi(object)]
pub struct PromptAuditOutput {
    pub total_chars: f64,
    pub total_tokens: f64,
    pub has_top_section: bool,
    pub top_index: u32,
    pub top_pct: f64,
    pub top_tokens: f64,
    pub breakdown: Vec<PromptSectionBreakdown>,
}

#[napi]
pub fn audit_prompt_sections(sections: Vec<PromptSectionInput>) -> PromptAuditOutput {
    let mapped: Vec<SectionInput<'_>> = sections
        .iter()
        .map(|item| {
            if item.is_numeric {
                SectionInput::NumericChars(item.numeric_chars)
            } else {
                SectionInput::Text(&item.text)
            }
        })
        .collect();

    let result = audit_core(&mapped);
    let (has_top_section, top_index, top_pct, top_tokens) = match result.top_section {
        Some(top) => (true, top.index as u32, top.pct, top.tokens),
        None => (false, 0, 0.0, 0.0),
    };

    PromptAuditOutput {
        total_chars: result.total_chars,
        total_tokens: result.total_tokens,
        has_top_section,
        top_index,
        top_pct,
        top_tokens,
        breakdown: result
            .breakdown
            .into_iter()
            .map(|item| PromptSectionBreakdown {
                index: item.index as u32,
                chars: item.chars,
                tokens: item.tokens,
                pct: item.pct,
            })
            .collect(),
    }
}

#[napi(object)]
pub struct PromptSectionTotalsInput {
    pub index: u32,
    pub chars: f64,
    pub tokens: f64,
}

#[napi(object)]
pub struct PromptAuditEntryInput {
    pub total_tokens: f64,
    pub sections: Vec<PromptSectionTotalsInput>,
}

#[napi(object)]
pub struct PromptAverageSection {
    pub index: u32,
    pub avg_chars: f64,
    pub avg_tokens: f64,
    pub avg_pct: f64,
}

#[napi]
pub fn aggregate_prompt_audit(
    section_count: u32,
    entries: Vec<PromptAuditEntryInput>,
) -> Vec<PromptAverageSection> {
    let mapped: Vec<AuditEntryTotals> = entries
        .into_iter()
        .map(|entry| AuditEntryTotals {
            total_tokens: entry.total_tokens,
            sections: entry
                .sections
                .into_iter()
                .map(|sec| SectionTotals {
                    index: sec.index as usize,
                    chars: sec.chars,
                    tokens: sec.tokens,
                })
                .collect(),
        })
        .collect();

    aggregate_core(section_count as usize, &mapped)
        .into_iter()
        .map(|row| PromptAverageSection {
            index: row.index as u32,
            avg_chars: row.avg_chars,
            avg_tokens: row.avg_tokens,
            avg_pct: row.avg_pct,
        })
        .collect()
}
