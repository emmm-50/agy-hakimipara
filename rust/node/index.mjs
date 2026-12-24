import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export function rankByBm25(items, queryText, opts = {}) {
  if (!Array.isArray(items) || !items.length) return [];
  const getText = typeof opts.getText === 'function'
    ? opts.getText
    : (x) => x?.content ?? x?.text ?? x ?? '';
  const k1 = Number(opts.k1);
  const b = Number(opts.b);
  const minScore = Number(opts.minScore);
  const query = String(queryText ?? '');
  // Like the JS ranker, skip all getText calls for an empty or stopword-only query.
  if (!native.hasTokens(query)) return [];

  const texts = new Array(items.length);
  for (let i = 0; i < texts.length; i += 1) {
    texts[i] = String(getText(items[i]) ?? '');
  }
  return native.rankTexts(texts, query, k1, b, minScore)
    .map(({ index, score }) => ({ item: items[index], score, index }));
}
