use hakimi_bm25::usage::{normalize_usage, UsageInput};
use napi_derive::napi;

#[napi(object)]
pub struct AgyUsageInput {
    pub input: f64,
    pub uncached: Option<f64>,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
    pub thinking: f64,
    pub total: f64,
    pub prompt: f64,
    pub has_input: bool,
    pub has_prompt: bool,
    pub includes_cache: Option<bool>,
    pub includes_cache_write: Option<bool>,
    pub prompt_includes_cache_write: Option<bool>,
    pub is_exclusive_input_model: bool,
}

#[napi(object)]
pub struct AgyUsageOutput {
    pub input: f64,
    pub input_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
    pub output_tokens: f64,
    pub reasoning_tokens: f64,
    pub measured_prompt: Option<f64>,
    pub total_tokens: f64,
}

#[napi]
pub fn normalize_agy_usage(input: AgyUsageInput) -> AgyUsageOutput {
    let result = normalize_usage(&UsageInput {
        input: input.input,
        uncached: input.uncached,
        cache_read: input.cache_read,
        cache_write: input.cache_write,
        output: input.output,
        thinking: input.thinking,
        total: input.total,
        prompt: input.prompt,
        has_input: input.has_input,
        has_prompt: input.has_prompt,
        includes_cache: input.includes_cache,
        includes_cache_write: input.includes_cache_write,
        prompt_includes_cache_write: input.prompt_includes_cache_write,
        is_exclusive_input_model: input.is_exclusive_input_model,
    });
    AgyUsageOutput {
        input: result.input,
        input_tokens: result.input_tokens,
        cache_read_tokens: result.cache_read_tokens,
        cache_write_tokens: result.cache_write_tokens,
        output_tokens: result.output_tokens,
        reasoning_tokens: result.reasoning_tokens,
        measured_prompt: result.measured_prompt,
        total_tokens: result.total_tokens,
    }
}
