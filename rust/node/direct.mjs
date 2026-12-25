import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function sliceLines(text, spans, collapsed) {
  if (!spans.length) return [];
  const lines = new Array(spans.length);
  for (let i = 0; i < spans.length; i += 1) {
    lines[i] = text.slice(spans[i].start, spans[i].end);
  }
  return collapsed ? [lines.join('\n')] : lines;
}

export function isSilentMarker(text) {
  return native.isSilentMarker(String(text ?? ''));
}

export function isSendToolName(name) {
  return native.isSendToolName(String(name ?? ''));
}

export function splitDirectReplyMessagesV2(cleaned, maxBubbles = 4) {
  const text = String(cleaned ?? '');
  const { spans, collapsed } = native.splitDirectReply(text, Number(maxBubbles));
  return sliceLines(text, spans, collapsed);
}

export function classifyDirectReplyV2(rawPlain, maxBubbles = 4) {
  const raw = String(rawPlain ?? '');
  const result = native.classifyDirectReply(raw, Number(maxBubbles));
  const cleaned = raw.slice(result.cleanedStart, result.cleanedEnd);
  const messages = sliceLines(cleaned, result.spans, result.collapsed);
  return { kind: result.kind, cleaned, messages };
}
