use hakimi_bm25::direct as core;
use napi_derive::napi;

#[napi(object)]
pub struct Utf16Span {
    pub start: u32,
    pub end: u32,
}

#[napi(object)]
pub struct DirectReplySplit {
    pub spans: Vec<Utf16Span>,
    pub collapsed: bool,
}

#[napi(object)]
pub struct DirectReplyResult {
    pub kind: String,
    pub cleaned_start: u32,
    pub cleaned_end: u32,
    pub spans: Vec<Utf16Span>,
    pub collapsed: bool,
}

fn to_napi_spans(spans: Vec<core::Utf16Span>) -> Vec<Utf16Span> {
    spans
        .into_iter()
        .map(|span| Utf16Span {
            start: span.start as u32,
            end: span.end as u32,
        })
        .collect()
}

#[napi]
pub fn is_silent_marker(text: String) -> bool {
    core::is_silent_marker(&text)
}

#[napi]
pub fn is_send_tool_name(name: String) -> bool {
    core::is_send_tool_name(&name)
}

#[napi]
pub fn split_direct_reply(cleaned: String, max_bubbles: f64) -> DirectReplySplit {
    let plan = core::split_direct_reply_plan(&cleaned, max_bubbles);
    DirectReplySplit {
        spans: to_napi_spans(plan.spans),
        collapsed: plan.collapsed,
    }
}

#[napi]
pub fn classify_direct_reply(raw_plain: String, max_bubbles: f64) -> DirectReplyResult {
    let plan = core::classify_direct_reply_plan(&raw_plain, max_bubbles);
    DirectReplyResult {
        kind: plan.kind.as_str().to_owned(),
        cleaned_start: plan.cleaned.start as u32,
        cleaned_end: plan.cleaned.end as u32,
        spans: to_napi_spans(plan.split.spans),
        collapsed: plan.split.collapsed,
    }
}
