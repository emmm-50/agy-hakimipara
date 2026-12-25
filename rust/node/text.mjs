import { createRequire } from 'node:module';

export { mdToPlain } from '../../src/md-to-plain.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function normalizeLimit(max) {
  const num = Number(max);
  return Number.isFinite(num) ? Math.max(0, Math.floor(num)) : 0;
}

export function splitForQQ(text, max = 4000) {
  const safeMax = Number.isFinite(max) && max >= 1 ? Math.floor(max) : 4000;
  if (text.length === 0) return [];
  if (text.length <= safeMax) return [text];
  const cuts = native.splitForQqCuts(Buffer.from(text, 'utf16le'), safeMax);
  const parts = new Array(cuts.length);
  let start = 0;
  for (let i = 0; i < cuts.length; i += 1) {
    parts[i] = text.slice(start, cuts[i]);
    start = cuts[i];
  }
  return parts;
}

export function truncateText(value, max) {
  const s = String(value ?? '');
  const limit = normalizeLimit(max);
  if (limit === 0) return '';
  if (s.length <= limit) return s;
  const cut = native.truncateTextCut(Buffer.from(s, 'utf16le'), limit);
  return s.slice(0, cut);
}

export function truncateTextTail(value, max) {
  const s = String(value ?? '');
  const limit = normalizeLimit(max);
  if (limit === 0) return '';
  if (s.length <= limit) return s;
  const start = native.truncateTextTailStart(Buffer.from(s, 'utf16le'), limit);
  return s.slice(start);
}
