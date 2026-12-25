import { formatWakeSnapshotCompactV2 as formatJs, dedupeSessionMemoryInjectionV2 as dedupeJs } from '../../src/wake-compact.js';
import { createRequire } from 'node:module';
import { truncateText } from './text.mjs';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function normalizeCompactMessage(msg, internId, triggerSeq = 0) {
  if (!msg || typeof msg === 'string') {
    return { isEmpty: !msg, isRaw: Boolean(msg), at: '', isSelf: false, isOwner: false,
      sender: '', body: msg || '', hasMedia: false, messageId: '', messageIdKey: '',
      firstMediaSummary: '', mediaCount: 0, forwardIds: [], hasQuote: false, quoteSender: '',
      quoteText: '', replyToKey: '', preview: false, seqMatchesTrigger: false };
  }
  const hasMedia = Boolean(msg.hasMedia && msg.messageId);
  const mediaList = hasMedia && Array.isArray(msg.media) ? msg.media : [];
  const forwardIds = Array.isArray(msg.forwardIds) && msg.forwardIds.length
    ? msg.forwardIds.map((id) => (id == null ? '' : String(id)))
    : [];
  const hasQuote = Boolean(msg.quote);
  return {
    isEmpty: false,
    isRaw: false,
    at: msg.at ? String(msg.at) : '',
    isSelf: Boolean(msg.isSelf),
    isOwner: Boolean(msg.isOwner),
    sender: String(msg.sender || msg.userId || ''),
    body: String(msg.text || msg.plain || '').trim(),
    hasMedia,
    messageId: msg.messageId ? String(msg.messageId) : '',
    messageIdKey: internId(msg.messageId),
    firstMediaSummary: hasMedia ? String(mediaList[0]?.summary || '[图片]') : '',
    mediaCount: mediaList.length,
    forwardIds,
    hasQuote,
    quoteSender: hasQuote ? String(msg.quote.sender || '') : '',
    quoteText: hasQuote ? truncateText(msg.quote.text, 140) : '',
    replyToKey: hasQuote ? internId(msg.replyToMessageId) : '',
    preview: Boolean(msg.preview),
    seqMatchesTrigger: Boolean(triggerSeq && msg.seq === triggerSeq),
  };
}

export function formatWakeSnapshotCompactV2(snapshot) {
  if (!snapshot) return '';
  if (!Array.isArray(snapshot.messages) || !Array.isArray(snapshot.recent)) return formatJs(snapshot);
  // Preserve JS SameValueZero identity for messageId / replyToMessageId keys (e.g. 123 vs "123").
  const idKeys = new Map();
  const internId = (id) => {
    if (!id) return '';
    let key = idKeys.get(id);
    if (key === undefined) {
      key = String(idKeys.size + 1);
      idKeys.set(id, key);
    }
    return key;
  };
  const triggerSeq = !snapshot.trigger && snapshot.triggerSeq > 0 ? snapshot.triggerSeq : 0;
  const payload = {
    focused: Boolean(snapshot.focused),
    recent: snapshot.recent.map((msg) => normalizeCompactMessage(msg, internId)),
    messages: snapshot.messages.map((msg) => normalizeCompactMessage(msg, internId, triggerSeq)),
  };
  if (snapshot.trigger) {
    payload.trigger = normalizeCompactMessage(snapshot.trigger, internId);
  }
  // UTF-8 N-API strings cannot round-trip an isolated UTF-16 surrogate.
  const malformed = (m) => [m.body, m.sender, m.at, m.messageId, m.firstMediaSummary,
    m.quoteSender, m.quoteText, ...m.forwardIds].some((v) => !v.isWellFormed());
  if (payload.messages.some(malformed) || payload.recent.some(malformed) ||
      (payload.trigger && malformed(payload.trigger))) return formatJs(snapshot);
  return native.formatWakeSnapshotCompact(payload);
}

export function dedupeSessionMemoryInjectionV2(st, rawText) {
  const clean = String(rawText || '').trim();
  if (!clean) return { text: '', addedLines: [] };
  const seen = st?.injectedMemoryLines instanceof Set ? st.injectedMemoryLines : null;
  const hasSeen = Boolean(seen && seen.size > 0);
  const seenLines = [];
  if (hasSeen) {
    for (const entry of seen) {
      if (typeof entry === 'string') seenLines.push(entry);
    }
  }
  if (!clean.isWellFormed() || seenLines.some(s => !s.isWellFormed())) return dedupeJs(st, rawText);
  const lines = clean.split('\n').map((raw) => ({ raw, trimmed: raw.trim() }));
  return native.dedupeSessionMemoryInjection(clean, hasSeen, seenLines, lines);
}
