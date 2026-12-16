function count(value) {
  const n = Number(value);
  return Number.isFinite(n) ? Math.max(0, Math.round(n)) : 0;
}

export function normalizeAgyUsage(raw, model) {
  if (!raw || typeof raw !== 'object') return undefined;
  const uncached = raw.uncached_input_tokens ?? raw.uncachedInputTokens;
  const promptValue = raw.promptTokens ?? raw.prompt_tokens;
  const inputValue = raw.input_tokens ?? raw.inputTokens ?? promptValue ?? uncached;
  const input = count(inputValue);
  const cacheRead = count(raw.cache_read_tokens ?? raw.cacheReadTokens ?? raw.cacheReadInputTokens ?? raw.cachedTokens);
  const cacheWrite = count(raw.cache_write_tokens ?? raw.cache_creation_tokens ?? raw.cacheWriteTokens ?? raw.cacheCreationInputTokens);
  const output = count(raw.output_tokens ?? raw.outputTokens ?? raw.completionTokens);
  const thinking = count(raw.thinking_tokens ?? raw.thinkingTokens ?? raw.reasoning_tokens ?? raw.reasoningTokens);
  const total = count(raw.total_tokens ?? raw.totalTokens);
  const includesCache = raw.input_includes_cache ?? raw.inputIncludesCache;
  const includesCacheWrite = raw.input_includes_cache_write ?? raw.inputIncludesCacheWrite;
  const hasInput = inputValue != null && inputValue !== '' && Number.isFinite(Number(inputValue));
  const hasPrompt = promptValue != null && promptValue !== '' && Number.isFinite(Number(promptValue));
  const prompt = count(promptValue);
  const reportedInputTotal = hasPrompt ? prompt : (total ? total - output - thinking : null);

  const effectiveModel = String(model || raw.model || '').trim();
  // Anthropic/Claude 的 input_tokens 恒为不含 cache_read_tokens 的未命中部分；
  // agy CLI 的 total_tokens 常只把 input_tokens + output_tokens 相加（漏掉 cache_read），
  // 若按 total - output 反推会把冷缓存时 input >= cacheRead 的步骤误减去一次 cacheRead。
  const isExclusiveInputModel = /^claude\b/i.test(effectiveModel);

  let inputTokens = uncached == null ? input : count(uncached);
  if (uncached == null && cacheRead > 0 && input >= cacheRead) {
    const inclusiveGap = Math.min(Math.abs(input - reportedInputTotal), Math.abs(input + cacheWrite - reportedInputTotal));
    const exclusiveGap = Math.min(Math.abs(input + cacheRead - reportedInputTotal), Math.abs(input + cacheRead + cacheWrite - reportedInputTotal));
    if (includesCache === true || (
      includesCache == null && !isExclusiveInputModel && reportedInputTotal != null && inclusiveGap <= exclusiveGap
    )) {
      inputTokens -= cacheRead;
    }
  }
  const inputIncludesWrite = includesCacheWrite === true || (
    includesCacheWrite == null && !isExclusiveInputModel && total > 0 && total === inputTokens + cacheRead + output + thinking
  );
  if (uncached == null && inputIncludesWrite) inputTokens = Math.max(0, inputTokens - cacheWrite);
  const promptIncludesWrite = raw.prompt_includes_cache_write ?? raw.promptIncludesCacheWrite
    ?? (total > 0 && total === prompt + output + thinking);
  const measuredPrompt = hasPrompt
    ? prompt + (promptIncludesWrite ? 0 : cacheWrite)
    : (hasInput ? inputTokens + cacheRead + cacheWrite : null);
  const measuredTotal = inputTokens + cacheRead + cacheWrite + output + thinking;

  return {
    model: effectiveModel || undefined,
    inputTokens,
    cacheReadTokens: cacheRead,
    cacheWriteTokens: cacheWrite,
    outputTokens: output,
    reasoningTokens: thinking,
    promptTokenCount: Object.hasOwn(raw, 'promptTokenCount') ? raw.promptTokenCount : measuredPrompt,
    input_tokens: input,
    uncached_input_tokens: inputTokens,
    cache_read_tokens: cacheRead,
    output_tokens: output,
    thinking_tokens: thinking,
    total_tokens: isExclusiveInputModel ? Math.max(total, measuredTotal) : (total || measuredTotal),
  };
}

export function agyPromptTokens(usage) {
  return usage?.promptTokenCount ?? 0;
}
