//! JSON adapters for one prompt audit and its reported AGY usage. No log or pricing.
use crate::js::{js_to_number, js_to_string, js_trim, js_truthy, num_json};
use hakimi_bm25::prompt::{audit_prompt_sections, SectionInput};
use hakimi_bm25::usage::{normalize_usage, UsageInput};
use serde_json::{json, Value};
use std::borrow::Cow;

pub(crate) const LABELS: [(&str, &str); 8] = [
    ("role", "角色卡"),
    ("sqliteMemory", "SQLite 长期记忆"),
    ("sharedMemory", "跨端共享记忆"),
    ("legacyMemory", "前情 / 轻记忆"),
    ("stickers", "表情包策略"),
    ("slang", "群黑话词表"),
    ("snapshot", "未读消息快照"),
    ("systemGuide", "系统引导与规则"),
];

pub(crate) fn sections(input: &Value, reason: &str, sections: &Value) -> Value {
    let texts = LABELS.map(|(id, _)| match &sections[id] {
        Value::String(text) => Cow::Borrowed(text.as_str()),
        Value::Null | Value::Number(_) => Cow::Borrowed(""),
        v => Cow::Owned(js_to_string(v)),
    });
    let fields: Vec<_> = LABELS
        .iter()
        .zip(&texts)
        .map(|(&(id, _), text)| {
            sections[id]
                .as_f64()
                .map_or(SectionInput::Text(text), SectionInput::NumericChars)
        })
        .collect();
    let audit = audit_prompt_sections(&fields);
    let breakdown:Vec<_> = audit.breakdown.iter().map(|row| {
        let (id,label) = LABELS[row.index];
        json!({"id":id,"label":label,"chars":num_json(row.chars),"tokens":num_json(row.tokens),"pct":num_json(row.pct)})
    }).collect();
    let top = audit.top_section.map(|row| {
        let (id, label) = LABELS[row.index];
        json!({"id":id,"label":label,"pct":num_json(row.pct),"tokens":num_json(row.tokens)})
    });
    let now = js_to_number(&input["now"]);
    let time = if now.is_nan() || now == 0.0 {
        chrono::Utc::now().timestamp_millis().into()
    } else {
        num_json(now)
    };
    let key = input
        .get("key")
        .filter(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default();
    json!({"time":time,"key":key,"reason":reason,"totalChars":num_json(audit.total_chars),
        "totalTokens":num_json(audit.total_tokens),"topSection":top,"breakdown":breakdown})
}

fn exclusive(model: &str) -> bool {
    // JS /^claude\b/i uses an ASCII word boundary.
    model
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("claude"))
        && model
            .as_bytes()
            .get(6)
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
}

pub(crate) fn usage(raw: &Value, model: &Value) -> Value {
    if !raw.is_object() && !raw.is_array() {
        return Value::Null;
    }
    let first = |names: &[&str]| {
        names
            .iter()
            .find_map(|&name| raw.get(name).filter(|v| !v.is_null()))
    };
    let number = |names: &[&str]| first(names).map_or(0.0, js_to_number);
    let valid =
        |value: Option<&Value>| value.is_some_and(|v| v != "" && js_to_number(v).is_finite());
    let uncached = first(&["uncached_input_tokens", "uncachedInputTokens"]);
    let prompt = first(&["promptTokens", "prompt_tokens"]);
    let input = first(&["input_tokens", "inputTokens"])
        .or(prompt)
        .or(uncached);
    let model = [model, &raw["model"]]
        .into_iter()
        .find(|v| js_truthy(v))
        .map(js_to_string)
        .unwrap_or_default();
    let model = js_trim(&model);
    let u = normalize_usage(&UsageInput {
        input: input.map_or(0.0, js_to_number),
        uncached: uncached.map(js_to_number),
        cache_read: number(&[
            "cache_read_tokens",
            "cacheReadTokens",
            "cacheReadInputTokens",
            "cachedTokens",
        ]),
        cache_write: number(&[
            "cache_write_tokens",
            "cache_creation_tokens",
            "cacheWriteTokens",
            "cacheCreationInputTokens",
        ]),
        output: number(&["output_tokens", "outputTokens", "completionTokens"]),
        thinking: number(&[
            "thinking_tokens",
            "thinkingTokens",
            "reasoning_tokens",
            "reasoningTokens",
        ]),
        total: number(&["total_tokens", "totalTokens"]),
        prompt: prompt.map_or(0.0, js_to_number),
        has_input: valid(input),
        has_prompt: valid(prompt),
        includes_cache: first(&["input_includes_cache", "inputIncludesCache"]).map(|v| v == true),
        includes_cache_write: first(&["input_includes_cache_write", "inputIncludesCacheWrite"])
            .map(|v| v == true),
        prompt_includes_cache_write: first(&[
            "prompt_includes_cache_write",
            "promptIncludesCacheWrite",
        ])
        .map(js_truthy),
        is_exclusive_input_model: exclusive(model),
    });
    let prompt_count = raw
        .get("promptTokenCount")
        .cloned()
        .or_else(|| u.measured_prompt.map(num_json));
    let mut result = json!({
        "inputTokens":num_json(u.input_tokens),
        "cacheReadTokens":num_json(u.cache_read_tokens),
        "cacheWriteTokens":num_json(u.cache_write_tokens),
        "outputTokens":num_json(u.output_tokens),
        "reasoningTokens":num_json(u.reasoning_tokens),
        "promptTokenCount":prompt_count,
        "input_tokens":num_json(u.input),
        "uncached_input_tokens":num_json(u.input_tokens),
        "cache_read_tokens":num_json(u.cache_read_tokens),
        "output_tokens":num_json(u.output_tokens),
        "thinking_tokens":num_json(u.reasoning_tokens),
        "total_tokens":num_json(u.total_tokens),
    });
    if !model.is_empty() {
        result["model"] = model.into();
    }
    result
}
