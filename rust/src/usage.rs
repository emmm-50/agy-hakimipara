//! Normalization and token accounting for AGY usage records.

pub struct UsageInput {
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

pub struct NormalizedUsage {
    pub input: f64,
    pub input_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
    pub output_tokens: f64,
    pub reasoning_tokens: f64,
    pub measured_prompt: Option<f64>,
    pub total_tokens: f64,
}

fn count(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let rounded = crate::js_round(value);
    if rounded > 0.0 {
        rounded
    } else {
        0.0
    }
}

pub fn normalize_usage(raw: &UsageInput) -> NormalizedUsage {
    let input = count(raw.input);
    let cache_read = count(raw.cache_read);
    let cache_write = count(raw.cache_write);
    let output = count(raw.output);
    let thinking = count(raw.thinking);
    let total = count(raw.total);
    let prompt = count(raw.prompt);
    let reported_input_total = if raw.has_prompt {
        Some(prompt)
    } else if total > 0.0 {
        Some(total - output - thinking)
    } else {
        None
    };

    let mut input_tokens = match raw.uncached {
        Some(uncached) => count(uncached),
        None => input,
    };
    if raw.uncached.is_none() && cache_read > 0.0 && input >= cache_read {
        let inferred_inclusive = match reported_input_total {
            Some(reported) => {
                let inclusive_gap = (input - reported)
                    .abs()
                    .min((input + cache_write - reported).abs());
                let exclusive_gap = (input + cache_read - reported)
                    .abs()
                    .min((input + cache_read + cache_write - reported).abs());
                inclusive_gap <= exclusive_gap
            }
            None => false,
        };
        if matches!(raw.includes_cache, Some(true))
            || (raw.includes_cache.is_none() && !raw.is_exclusive_input_model && inferred_inclusive)
        {
            input_tokens -= cache_read;
        }
    }

    let input_includes_write = matches!(raw.includes_cache_write, Some(true))
        || (raw.includes_cache_write.is_none()
            && !raw.is_exclusive_input_model
            && total > 0.0
            && total == input_tokens + cache_read + output + thinking);
    if raw.uncached.is_none() && input_includes_write {
        let adjusted = input_tokens - cache_write;
        input_tokens = if adjusted > 0.0 { adjusted } else { 0.0 };
    }

    let prompt_includes_write = raw
        .prompt_includes_cache_write
        .unwrap_or_else(|| total > 0.0 && total == prompt + output + thinking);
    let measured_prompt = if raw.has_prompt {
        Some(
            prompt
                + if prompt_includes_write {
                    0.0
                } else {
                    cache_write
                },
        )
    } else if raw.has_input {
        Some(input_tokens + cache_read + cache_write)
    } else {
        None
    };
    let measured_total = input_tokens + cache_read + cache_write + output + thinking;
    let total_tokens = if raw.is_exclusive_input_model {
        total.max(measured_total)
    } else if total != 0.0 {
        total
    } else {
        measured_total
    };

    NormalizedUsage {
        input,
        input_tokens,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        output_tokens: output,
        reasoning_tokens: thinking,
        measured_prompt,
        total_tokens,
    }
}
