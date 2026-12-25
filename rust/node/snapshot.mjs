import { createRequire } from 'node:module';
import { compactModelMessage, describeAge } from '../../src/qq-model-view.js';
import { formatWakeSnapshotCompactV2 } from './compact.mjs';
import { readThroughSeqV2 } from './receipt.mjs';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

const pad2 = (n) => (n < 10 ? `0${n}` : String(n));

function localClockText(ms) {
  const d = new Date(Number(ms));
  if (!Number.isFinite(d.getTime())) return '';
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function findV2MessageBySeq(st, seq) {
  if (!st || !Number.isSafeInteger(seq)) return null;
  for (const list of [st.unread, st.recentMessages]) {
    const hit = (Array.isArray(list) ? list : []).find((m) => m && m.seq === seq);
    if (hit) return hit;
  }
  return null;
}

function snapshotVisibleMessagesV2(packet) {
  return [
    ...packet.messages,
    ...packet.recent,
    ...(packet.trigger && !packet.trigger.preview ? [packet.trigger] : []),
  ];
}

function optNum(value) {
  return value == null ? undefined : Number(value);
}

export function buildWakeSnapshotV2({
  key,
  st,
  triggerSeq = 0,
  includeRecent = true,
  focusId = null,
  context = {},
  wake = {},
  canReadUnread = false,
  canReadRecent = false,
  now = Date.now(),
} = {}) {
  const ctx = context && typeof context === 'object' ? context : {};
  const wakeCfg = wake && typeof wake === 'object' ? wake : {};
  const allowUnread = Boolean(canReadUnread);
  const allowRecent = Boolean(canReadRecent);
  const nowMs = Number(now);
  const recentMessages = Array.isArray(st?.recentMessages) ? st.recentMessages : [];
  const recentSelfTimes = [];
  for (const m of recentMessages) {
    if (m?.isSelf) recentSelfTimes.push(Number(m.time));
  }

  const plan = native.planWakeSnapshot({
    inlineWakeMessages: ctx.inlineWakeMessages === false ? false : undefined,
    canReadUnread: allowUnread,
    canReadRecent: allowRecent,
    includeRecent: Boolean(includeRecent),
    wakeMaxChars: optNum(ctx.wakeMaxChars),
    wakeMessageLimit: optNum(ctx.wakeMessageLimit),
    wakeRecentLimit: optNum(ctx.wakeRecentLimit),
    staleChatMinutes: optNum(wakeCfg.staleChatMinutes),
    staleSilentMinutes: optNum(wakeCfg.staleSilentMinutes),
    speakerWarmWindowMs: optNum(wakeCfg.speakerWarmWindowMs),
    hasFocus: Boolean(focusId),
    now: nowMs,
    lastSelfSentAt: Number(st?.lastSelfSentAt || 0),
    lastAiReplyAt: Number(st?.lastAiReplyAt || 0),
    focusAt: Number(st?.speakerActivity?.[focusId]?.focusAt || 0),
    recentSelfTimes,
    key: String(key || ''),
  });
  if (!plan.enabled) return null;

  const { maxChars, maxUnread } = plan;
  const unread = Array.isArray(st?.unread) ? st.unread : [];
  const newestIncoming = [...unread].reverse().find((m) => m && !m.isSelf) || null;
  const newestAgo = newestIncoming ? describeAge(newestIncoming.time, nowMs) : '';
  const packet = {
    messages: [],
    recent: [],
    now: localClockText(nowMs),
    ...(newestAgo ? { newestAgo } : {}),
    ...(triggerSeq > 0 ? { triggerSeq } : {}),
    unreadCount: unread.length,
    includedUnreadCount: 0,
    readThroughSeq: readThroughSeqV2(st),
    partial: unread.length > 0,
  };

  const packetRenderedLength = () => formatWakeSnapshotCompactV2(packet).length;
  const tryAdd = (field, msg) => {
    const previousThrough = packet.readThroughSeq;
    packet[field].push(compactModelMessage(msg, { now: nowMs }));
    packet.includedUnreadCount = packet.messages.length;
    packet.readThroughSeq = readThroughSeqV2(st, snapshotVisibleMessagesV2(packet));
    packet.partial = packet.messages.length < unread.length;
    if (packetRenderedLength() <= maxChars) return true;
    packet[field].pop();
    packet.includedUnreadCount = packet.messages.length;
    packet.readThroughSeq = previousThrough;
    packet.partial = packet.messages.length < unread.length;
    return false;
  };

  if (allowUnread) {
    // Oldest unread first: a budget cutoff must not silently acknowledge unseen messages.
    for (const msg of unread.slice(0, maxUnread)) if (!tryAdd('messages', msg)) break;
  }

  const trigger = findV2MessageBySeq(st, triggerSeq) || newestIncoming;
  if (allowUnread && trigger && !packet.messages.some((m) => m.seq === trigger.seq)) {
    const full = compactModelMessage(trigger, { now: nowMs });
    packet.trigger = full;
    if (packetRenderedLength() > maxChars) {
      packet.trigger = {
        seq: full.seq,
        messageId: full.messageId,
        hasMedia: full.hasMedia,
        sender: String(full.sender || '').slice(0, 24),
        ago: full.ago,
        at: full.at,
        text: String(full.plain || full.text || '').slice(0, 80),
        forwardIds: full.forwardIds?.slice(0, 1),
        preview: true,
      };
      while (packet.messages.length > 1 && packetRenderedLength() > maxChars) packet.messages.pop();
      if (packetRenderedLength() > maxChars) {
        delete packet.trigger.sender;
        packet.trigger.text = packet.trigger.text.slice(0, 32);
        if (packet.messages.length && packetRenderedLength() > maxChars) {
          const oldest = packet.messages[0];
          packet.messages[0] = {
            seq: oldest.seq,
            messageId: oldest.messageId,
            hasMedia: oldest.hasMedia,
            at: oldest.at,
            text: String(oldest.plain || oldest.text || '').slice(0, 48),
          };
        }
      }
    }
    packet.includedUnreadCount = packet.messages.length;
    packet.partial = packet.messages.length < unread.length;
    packet.readThroughSeq = readThroughSeqV2(st, snapshotVisibleMessagesV2(packet));
  }

  if (plan.shouldReadRecent) {
    const visible = snapshotVisibleMessagesV2(packet);
    // Preserve native JS Set identity (number vs string, reference identity, lone surrogates).
    const keys = new Map();
    const idKey = value => {
      if (!value) return undefined;
      if (!keys.has(value)) keys.set(value, String(keys.size + 1));
      return keys.get(value);
    };
    const initialSeenSeqs = [];
    for (const m of [...unread, ...visible, packet.trigger]) {
      if (typeof m?.seq === 'number') initialSeenSeqs.push(m.seq);
    }
    const initialSeenIds = [];
    for (const m of unread) {
      const mid = idKey(m?.messageId);
      if (mid !== undefined) initialSeenIds.push(mid);
    }
    for (const m of visible) {
      const mid = idKey(m?.messageId);
      if (mid !== undefined) initialSeenIds.push(mid);
      const rid = idKey(m?.replyToMessageId);
      if (rid !== undefined) initialSeenIds.push(rid);
    }
    const triggerMid = idKey(packet.trigger?.messageId);
    if (triggerMid !== undefined) initialSeenIds.push(triggerMid);

    const shownContextSeqs = st?.shownContextSeqs;
    const candidates = native.filterRecentCandidates({
      cold: plan.cold,
      focusId: idKey(focusId),
      now: nowMs,
      chatMs: plan.chatMs,
      silentMs: plan.silentMs,
      initialSeenSeqs,
      initialSeenIds,
      recentMessages: recentMessages.map((m) => ({
        present: Boolean(m),
        seq: typeof m?.seq === 'number' ? m.seq : undefined,
        alreadyShown: Boolean(m && shownContextSeqs?.has(m.seq)),
        messageId: m ? idKey(m.messageId) : undefined,
        replyToMessageId: m ? idKey(m.replyToMessageId) : undefined,
        userId: m ? idKey(m.userId) : undefined,
        relatedSpeakerId: m ? idKey(m.relatedSpeaker?.id) : undefined,
        time: m ? Number(m.time) : undefined,
      })),
    });

    packet.focused = plan.cold;
    let state = {
      cursor: 0,
      acceptedCount: 0,
      olderCount: 0,
      cold: plan.cold,
      recentLimit: plan.recentLimit,
      seenSeqs: [],
      seenIds: [],
    };
    while (true) {
      const step = native.stepRecentSelection(candidates, state);
      state = step.state;
      if (step.candidateIndex == null) break;
      const cand = candidates[step.candidateIndex];
      if (!tryAdd('recent', recentMessages[cand.index])) continue;
      state = native.commitRecentSelection(cand, state);
    }
    packet.recent.reverse();
  }

  packet.focusId = focusId || null;
  packet.isGroup = plan.isGroup;
  return packet;
}
