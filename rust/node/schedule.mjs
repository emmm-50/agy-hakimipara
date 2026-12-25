import { createRequire } from 'node:module';
import { looksLikeUnfinished } from '../../src/v2-wait.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export function planWakeSchedule({
  reason,
  seq: _seq = 0,
  now,
  direct = false,
  batchMs,
  directMs,
  replayed = false,
  merge,
  msg,
  lastIncomingAt,
  lastSent,
  warmMs,
} = {}) {
  const rawReason = String(reason ?? '');
  const cleanReason = rawReason.trim();
  const hasMsg = Boolean(msg);
  const msgHasMedia = Boolean(msg?.hasMedia);
  const msgHasForward = Boolean(msg?.hasForward);
  const plain = String(msg?.plain ?? '').trim();
  const msgPlainNonEmpty = Boolean(plain);
  const msgUnfinished = Boolean(
    hasMsg && !msgHasMedia && !msgHasForward && plain && looksLikeUnfinished(plain),
  );
  return native.planWakeSchedule({
    reason: rawReason,
    cleanReason,
    now: Number(now),
    direct: Boolean(direct),
    batchMs: Number(batchMs),
    directMs: Number(directMs),
    replayed: Boolean(replayed),
    mergeEnabled: Boolean(merge?.enabled),
    mergeWaitMs: Number(merge?.waitMs),
    mergeMaxWaitMs: Number(merge?.maxWaitMs),
    msgTime: Number(msg?.time),
    hasMsg,
    msgHasMedia,
    msgHasForward,
    msgPlainNonEmpty,
    msgUnfinished,
    lastIncomingAt: Number(lastIncomingAt),
    lastSent: Number(lastSent),
    warmMs: Number(warmMs),
  });
}

export function planPendingWake({
  reason: _reason,
  seq = 0,
  priority,
  currentPriority,
  pendingSeq = 0,
  direct = false,
  deadlineAt = 0,
  dueAt,
  now,
  directMs,
} = {}) {
  const result = native.planPendingWake({
    seq: Number(seq),
    priority: Number(priority),
    currentPriority: Number(currentPriority),
    pendingSeq: Number(pendingSeq),
    direct: Boolean(direct),
    deadlineAt: Number(deadlineAt) || 0,
    dueAt: Number(dueAt),
    now: Number(now),
    directMs: Number(directMs),
  });
  return {
    replace: result.replace,
    deadlineAt: result.deadlineAt,
    armDelayMs: result.armDelayMs ?? null,
  };
}
