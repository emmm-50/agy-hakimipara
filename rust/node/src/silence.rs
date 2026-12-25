use hakimi_bm25::silence::{evaluate_silence, SilenceInput};
use napi_derive::napi;

#[napi(object)]
pub struct SilenceDecision {
    pub speak: bool,
    pub blocked: bool,
    pub bypassed: bool,
    pub would_skip: bool,
    pub score: f64,
    pub reason: String,
    pub verdict: String,
}

#[napi]
pub fn evaluate_silence_decision(
    text: String,
    reason: String,
    recent_self: bool,
    mode: String,
    threshold: f64,
) -> SilenceDecision {
    let decision = evaluate_silence(SilenceInput {
        text: &text,
        reason: &reason,
        recent_self,
        mode: &mode,
        threshold,
    });
    SilenceDecision {
        speak: decision.speak,
        blocked: decision.blocked,
        bypassed: decision.bypassed,
        would_skip: decision.would_skip,
        score: decision.score,
        reason: decision.reason,
        verdict: decision.verdict.to_owned(),
    }
}
