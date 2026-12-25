import { createRequire } from 'node:module';
import { selectHybridMemories as selectWithRanker } from '../../src/bm25-search.js';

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

export function fuseRrfAndMmr(rankLists = [], opts = {}) {
  const limit = Math.max(0, Number(opts.limit) || 6);
  if (limit <= 0) return [];
  const k = Math.max(1, Number(opts.rrfK) || 60);
  const lambda = Math.min(1, Math.max(0, Number(opts.mmrLambda ?? 0.72)));
  const getId = typeof opts.getId === 'function' ? opts.getId : (x, idx) => x?.id ?? idx;
  const getText = typeof opts.getText === 'function' ? opts.getText : (x) => x?.content ?? x?.text ?? '';
  const getDecay = typeof opts.getDecay === 'function' ? opts.getDecay : () => 1;

  // Keep JS identity and UTF-16 keys on this side of the native boundary.
  const entries = new Map();
  let order = 0;
  for (const list of Array.isArray(rankLists) ? rankLists : []) {
    const items = Array.isArray(list?.items) ? list.items : [];
    const weight = Number(list?.weight ?? 1) || 1;
    for (let rank = 0; rank < items.length; rank += 1) {
      const item = items[rank];
      if (!item) continue;
      const key = String(getId(item, order++));
      let entry = entries.get(key);
      if (!entry) {
        const decay = Number(getDecay(item));
        entry = { item, decay: Number.isFinite(decay) ? decay : 1, ranks: [] };
        entries.set(key, entry);
      }
      entry.ranks.push([rank, weight]);
    }
  }

  const rows = [...entries.values()];
  const candidates = rows.map(({ item, decay, ranks }) => ({
    text: decay > 0 ? String(getText(item) ?? '') : '',
    decay,
    ranks,
  }));
  return native.fuseItems(candidates, limit, k, lambda).map((index) => rows[index].item);
}

export function cosineSimilarity(vecA, vecB) {
  if (!Array.isArray(vecA) || !Array.isArray(vecB) || !vecA.length || vecA.length !== vecB.length) {
    return 0;
  }
  const a = new Array(vecA.length);
  const b = new Array(vecA.length);
  for (let i = 0; i < vecA.length; i += 1) {
    a[i] = Number(vecA[i]) || 0;
    b[i] = Number(vecB[i]) || 0;
  }
  return native.cosineSimilarity(a, b);
}

export function tokenizeMultilingual(text) {
  return native.tokenizeText(String(text ?? ''));
}

export function jaccardBigram(a, b) {
  return native.jaccardBigram(String(a ?? ''), String(b ?? ''));
}

export function selectHybridMemories(allItems, opts = {}, ranker = rankByBm25) {
  // An explicitly supplied scorer keeps the original callback-based selection path.
  if (ranker !== rankByBm25) return selectWithRanker(allItems, opts, ranker);
  const list = Array.isArray(allItems) ? allItems : [];
  const limit = Math.max(0, Number(opts.limit) || 12);
  if (!list.length || limit <= 0) return [];
  const isPinned = typeof opts.isPinned === 'function' ? opts.isPinned : (x) => Boolean(x?.pinned);
  const getTime = typeof opts.getTime === 'function' ? opts.getTime : (x) => x?.updatedAt ?? x?.createdAt ?? 0;
  const getText = typeof opts.getText === 'function' ? opts.getText : (x) => x?.content ?? x?.text ?? '';
  const query = String(opts.queryText || '').trim();
  const overflow = list.length > limit;
  const keys = new Map();
  const pins = new Set();
  // Rows carry identity, pin status, timestamp and text. Do not extract text for
  // pinned items removed from the scoring pool, or when pins fill every slot.
  const rows = Array.from(list, (item) => {
    if (!keys.has(item)) keys.set(item, keys.size + 1);
    const key = overflow && !item ? 0 : keys.get(item);
    const pinned = Boolean(isPinned(item));
    if (overflow && pinned && key) pins.add(key);
    return [key, pinned, Number(getTime(item)) || 0, ''];
  });
  if (pins.size < limit && query && native.hasTokens(query)) {
    for (let i = 0; i < rows.length; i += 1) {
      if (!pins.has(rows[i][0])) rows[i][3] = String(getText(list[i]) ?? '');
    }
  }
  return native.selectHybrid(rows, query, limit).map((i) => list[i]);
}

export function computeMemoryDecayFactor(updatedAt, nowMs = Date.now(), { isTransient = false, importance = 3 } = {}) {
  if (Number(importance) >= 5) return 1;
  const timestamp = Number(updatedAt) || 0;
  return native.memoryDecay(timestamp > 0 ? nowMs - timestamp : null, Boolean(isTransient));
}
