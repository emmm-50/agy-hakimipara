import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function flagTriState(value) {
  if (value === true) return true;
  if (value == null) return undefined;
  return false;
}

export function normalizeAgyUsage(raw, model) {
  if (!raw || typeof raw !== 'object') return undefined;
  const uncached = raw.uncached_input_tokens ?? raw.uncachedInputTokens;
  const promptValue = raw.promptTokens ?? raw.prompt_tokens;
  const inputValue = raw.input_tokens ?? raw.inputTokens ?? promptValue ?? uncached;
  const input = Number(inputValue);
  const cacheRead = Number(raw.cache_read_tokens ?? raw.cacheReadTokens ?? raw.cacheReadInputTokens ?? raw.cachedTokens);
  const cacheWrite = Number(raw.cache_write_tokens ?? raw.cache_creation_tokens ?? raw.cacheWriteTokens ?? raw.cacheCreationInputTokens);
  const output = Number(raw.output_tokens ?? raw.outputTokens ?? raw.completionTokens);
  const thinking = Number(raw.thinking_tokens ?? raw.thinkingTokens ?? raw.reasoning_tokens ?? raw.reasoningTokens);
  const total = Number(raw.total_tokens ?? raw.totalTokens);
  const includesCache = raw.input_includes_cache ?? raw.inputIncludesCache;
  const includesCacheWrite = raw.input_includes_cache_write ?? raw.inputIncludesCacheWrite;
  const hasInput = inputValue != null && inputValue !== '' && Number.isFinite(input);
  const prompt = Number(promptValue);
  const hasPrompt = promptValue != null && promptValue !== '' && Number.isFinite(prompt);

  const effectiveModel = String(model || raw.model || '').trim();
  const isExclusiveInputModel = /^claude\b/i.test(effectiveModel);
  const uncachedNumber = uncached == null ? undefined : Number(uncached);
  const promptIncludesWriteRaw = raw.prompt_includes_cache_write ?? raw.promptIncludesCacheWrite;

  const counts = native.normalizeAgyUsage({
    input,
    uncached: uncachedNumber,
    cacheRead,
    cacheWrite,
    output,
    thinking,
    total,
    prompt,
    hasInput,
    hasPrompt,
    includesCache: flagTriState(includesCache),
    includesCacheWrite: flagTriState(includesCacheWrite),
    promptIncludesCacheWrite: promptIncludesWriteRaw == null ? undefined : Boolean(promptIncludesWriteRaw),
    isExclusiveInputModel,
  });

  return {
    model: effectiveModel || undefined,
    inputTokens: counts.inputTokens,
    cacheReadTokens: counts.cacheReadTokens,
    cacheWriteTokens: counts.cacheWriteTokens,
    outputTokens: counts.outputTokens,
    reasoningTokens: counts.reasoningTokens,
    promptTokenCount: Object.hasOwn(raw, 'promptTokenCount')
      ? raw.promptTokenCount
      : (counts.measuredPrompt ?? null),
    input_tokens: counts.input,
    uncached_input_tokens: counts.inputTokens,
    cache_read_tokens: counts.cacheReadTokens,
    output_tokens: counts.outputTokens,
    thinking_tokens: counts.reasoningTokens,
    total_tokens: counts.totalTokens,
  };
}

export function agyPromptTokens(usage) {
  return usage?.promptTokenCount ?? 0;
}
