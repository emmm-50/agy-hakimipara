import { createRequire } from 'node:module';
import { computeLocalSemanticVector as jsVector, l2NormalizeVector } from '../../src/semantic-backend.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export function computeLocalSemanticVector(text, dim = 256) {
  const d = Math.min(512, Math.max(32, Math.round(Number(dim) || 256)));
  const raw = String(text ?? '');
  // embedText may slice a surrogate pair at its 2000-code-unit boundary.
  if (!raw.isWellFormed()) return jsVector(raw, d);
  const normalized = raw.toLowerCase().replace(/\s+/g, ' ').trim();
  return l2NormalizeVector(native.localFeatures(normalized, d));
}
