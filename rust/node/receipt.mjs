import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');
const THROUGH_SEQ_ERROR = 'throughSeq 必须是不超过已展示连续消息水位的非负安全整数；请先读取未读消息并使用返回的 readThroughSeq';

// Keep non-number JS values out of native coercion so Rust handles safe-integer checks.
function rawNumber(value) {
  return typeof value === 'number' ? value : Number.NaN;
}

function rawSeqsFromIterable(values) {
  const out = [];
  for (const seq of values) out.push(rawNumber(seq));
  return out;
}

function rawMessageSeqs(messages) {
  const out = new Array(messages.length);
  for (let i = 0; i < messages.length; i += 1) {
    out[i] = rawNumber(messages[i].seq);
  }
  return out;
}

function rawOptionalMessageSeqs(messages) {
  const out = [];
  for (const msg of messages) out.push(rawNumber(msg?.seq));
  return out;
}

export function readThroughSeqV2(st, additional = []) {
  return native.readThroughSeq(
    rawSeqsFromIterable(st.modelSeenSeqs || []),
    rawOptionalMessageSeqs(additional),
    rawMessageSeqs(st.unread),
    rawNumber(st.lastUnreadSeq),
    rawNumber(st.lastReadThroughSeq),
  );
}

export function noteModelMessagesV2(st, messages) {
  // Keep quote ID matching and Set ownership on the JS side.
  const quoted = new Set();
  const messageSeqs = [];
  for (const msg of messages) {
    messageSeqs.push(rawNumber(msg?.seq));
    const replyId = msg?.replyToMessageId;
    if (replyId) quoted.add(replyId);
  }
  const recentSeqs = new Array(st.recentMessages.length);
  const quotedRecentSeqs = [];
  for (let i = 0; i < st.recentMessages.length; i += 1) {
    const msg = st.recentMessages[i];
    const seq = rawNumber(msg.seq);
    recentSeqs[i] = seq;
    if (quoted.size && quoted.has(msg.messageId)) quotedRecentSeqs.push(seq);
  }
  const result = native.noteModelMessages({
    recentSeqs,
    shownContextSeqs: rawSeqsFromIterable(st.shownContextSeqs ?? []),
    messageSeqs,
    quotedRecentSeqs,
    unreadSeqs: rawMessageSeqs(st.unread),
    modelSeenSeqs: rawSeqsFromIterable(st.modelSeenSeqs || []),
    lastUnreadSeq: rawNumber(st.lastUnreadSeq),
    lastReadThroughSeq: rawNumber(st.lastReadThroughSeq),
  });
  st.shownContextSeqs = new Set(result.shownContextSeqs);
  st.modelSeenSeqs = new Set(result.modelSeenSeqs);
  return result.readThroughSeq;
}

export function requestedReadThroughSeqV2(st, body, isAgent) {
  if (!Object.prototype.hasOwnProperty.call(body, 'throughSeq')) return null;
  const seq = body.throughSeq;
  const valid = native.isValidReadThroughSeq(
    rawNumber(seq),
    Boolean(isAgent),
    rawSeqsFromIterable(st.modelSeenSeqs || []),
    rawMessageSeqs(st.unread),
    rawNumber(st.lastUnreadSeq),
    rawNumber(st.lastReadThroughSeq),
  );
  if (!valid) {
    const error = new Error(THROUGH_SEQ_ERROR);
    error.statusCode = 400;
    throw error;
  }
  return seq;
}

export function acknowledgeMessagesV2(st, throughSeq) {
  const unreadSeqs = rawMessageSeqs(st.unread);
  const clearAll = throughSeq === null;
  const result = native.acknowledgeMessages(
    unreadSeqs,
    clearAll,
    clearAll ? 0 : rawNumber(throughSeq),
    rawNumber(st.lastUnreadSeq),
    rawNumber(st.lastReadThroughSeq),
  );
  st.unread = result.keepIndices.map((index) => st.unread[index]);
  st.lastReadThroughSeq = result.lastReadThroughSeq;
  noteModelMessagesV2(st, []);
  return result.removedCount;
}
