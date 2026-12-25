import { sanitizeDisplayName } from "../../src/memory-sqlite.js";
import { createRequire } from 'node:module';
import {
  normalizeMessageMergeConfig,
  speakerWakePolicy,
  takeSpeakerWakeChance,
} from './wake.mjs';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function boundedTimerDelay(value, fallback = 0, min = 0, max = 86400000) {
  const n = Number(value);
  return Math.min(max, Math.max(min, Math.round(Number.isFinite(n) ? n : fallback)));
}

function normalWakeBatchMs(st) {
  return boundedTimerDelay(Number(st.wakeConfig?.batchWindowMs) || 2800, 2800, 1000, 3600000);
}


function isDirectedAtAi(textContent) {
  const lower = String(textContent ?? '').toLowerCase();
  const aiMention = /gemini|claude|chatgpt|gpt|哈基米|小猫|猫猫|\bai\b|人工智障|机器人|模型/.test(lower);
  const challenge = /强|弱|行不行|能不能|会不会|是不是|一半|水平|垃圾|废物|白嫖|菜|不如|厉害|赢|输|比.*强|比.*弱/.test(lower);
  const question = /[?？吗呢吧]|怎么|为什么|哪|谁/.test(lower);
  if (aiMention && (question || challenge)) return true;
  if (/(你|您).{0,10}(吗|呢|？|\?|怎么|是不是|能不能|行不行|有没有|有|没有|比|不如|强|弱|一半|厉害|垃圾|菜|赢|输)/.test(lower)) return true;
  if (/^(你|您)(是不是|行不行|能不能|会不会|觉得|有|没有)/.test(lower)) return true;
  if (/(你|您)是[^？?。！!]{0,14}(还是|或者|吗|么|？|\?)/.test(lower)) return true;
  if (/怎么不说话|人呢|回我|说话啊|理我|别装死|在不在|装死|说话/.test(lower)) return true;
  return false;
}

function configuredSpeakerProbability(wake, speakerId) {
  const probabilities = wake?.speakerProbabilities;
  if (!speakerId || !probabilities || !Object.hasOwn(probabilities, speakerId)) return null;
  const value = Number(probabilities[speakerId]);
  return Number.isFinite(value) ? value : null;
}

function lastSelfSentAtMs(st) {
  const last = Math.max(st.lastSelfSentAt || 0, st.lastAiReplyAt || 0);
  if (last > 0) return last;
  const list = Array.isArray(st?.recentMessages) ? st.recentMessages : [];
  for (let i = list.length - 1; i >= 0; i--) {
    const m = list[i];
    if (m?.isSelf && Number.isFinite(Number(m.time)) && Number(m.time) > 0) return Number(m.time);
  }
  return 0;
}

function resolveSpeakerWakePolicy(wake, st, id, related = false, now = Date.now(), beforeSeq = null) {
  const lastSent = lastSelfSentAtMs(st);
  const warmAt = related
    ? lastSent
    : (Array.isArray(st?.recentMessages)
      ? st.recentMessages.findLast(
        (m) => m.userId === id && m.seq < beforeSeq && !m.isSelf && m.kind !== 'poke' && !m.recalled,
      )?.time ?? 0
      : 0);
  return speakerWakePolicy(wake ?? {}, id, st.speakerActivity?.[id], lastSent, now, related, warmAt);
}

export function relatedSpeakerV2(event, quotedUserId, wake) {
  const aliases = wake?.speakerAliases;
  if (!aliases) return null;
  const author = String(event?.user_id ?? event?.sender?.user_id ?? '');
  const parts = Array.isArray(event?.message) ? event.message : [];
  const atIds = [];
  for (const seg of parts) {
    if (seg?.type === 'at') atIds.push(String(seg.data?.qq));
  }
  const text = typeof event?.message === 'string'
    ? event.message
    : parts.filter((s) => s?.type === 'text').map((s) => s.data?.text || '').join(' ');
  const entries = Object.keys(aliases).map((id) => ({
    id,
    probability: configuredSpeakerProbability(wake, id) ?? undefined,
    aliases: Array.isArray(aliases[id])
      ? aliases[id].filter((name) => typeof name === 'string' && name)
      : [],
  }));
  return native.relatedSpeaker(
    author,
    typeof quotedUserId === 'string' ? quotedUserId : undefined,
    atIds,
    text,
    entries,
  );
}

export function evaluateWakeTriggerV2({
  st,
  event,
  kind,
  plainContent,
  quoteTargetIsSelf,
  related,
  triggerSeq = st?.lastUnreadSeq,
  wake,
  selfNickname,
  selfUserId,
  muted,
  now = Date.now(),
  random = Math.random,
} = {}) {
  const effectiveSelfId = String(event?.self_id ?? selfUserId ?? '');
  const fallbackSelfId = String(selfUserId ?? '');
  const atSegments = [];
  if (Array.isArray(event?.message)) {
    for (const seg of event.message) {
      if (seg?.type === 'at') {
        atSegments.push({
          exact: String(seg.data?.qq),
          normalized: String(seg.data?.qq ?? '').trim().toLowerCase(),
        });
      }
    }
  }
  const tr = st?.wakeConfig?.triggers ?? {};
  const keywords = Array.isArray(tr.keywords) ? tr.keywords.map((kw) => String(kw ?? '')) : [];
  const pre = native.decidePreSpeaker({
    isPrivate: kind === 'private',
    muted: Boolean(muted),
    effectiveSelfId,
    fallbackSelfId,
    atSegments,
    postMuteWaitExplicitAt: Boolean(st?.postMuteWaitExplicitAt),
    atMention: Boolean(tr.atMention),
    quoteTargetIsSelf: Boolean(quoteTargetIsSelf),
    nameMention: Boolean(tr.nameMention),
    selfNickname: selfNickname ? String(selfNickname) : '',
    plainContent: String(plainContent ?? ''),
    keywords,
  });
  if (pre.clearPostMute) {
    st.postMuteWaitExplicitAt = false;
  }
  if (pre.action === 'return') {
    return pre.reason ?? null;
  }

  const speakerId = String(event?.user_id ?? event?.sender?.user_id ?? '');
  const targetId = related?.id ?? speakerId;
  if (configuredSpeakerProbability(wake, targetId) != null) {
    const policy = resolveSpeakerWakePolicy(wake, st, targetId, !!related, now, triggerSeq);
    const labelRaw = policy
      ? (wake?.speakerAliases?.[targetId]?.[0] || event?.sender?.card || event?.sender?.nickname)
      : '';
    const decision = native.decideSpeakerWake(
      !!related,
      Boolean(related?.directed),
      policy ? Number(policy.probability) : undefined,
      targetId,
      policy ? sanitizeDisplayName(labelRaw) : '',
    );
    if (decision.action === 'return') {
      return decision.reason ?? null;
    }
    const merge = normalizeMessageMergeConfig(wake);
    const waitMs = merge.enabled ? merge.waitMs : normalWakeBatchMs(st);
    return takeSpeakerWakeChance(st, policy.probability, {
      now,
      waitMs,
      maxWaitMs: merge.enabled ? merge.maxWaitMs : waitMs,
      random,
    }) ? decision.reason : null;
  }

  const speakerIds = Array.isArray(tr.speakerIds) ? tr.speakerIds.map((id) => String(id)) : [];
  const speakerDisplay = speakerIds.length
    ? sanitizeDisplayName(event?.sender?.card || event?.sender?.nickname)
    : '';
  const postInput = {
    anyMessage: Boolean(tr.anyMessage),
    question: Boolean(tr.question),
    directedAtAi: undefined,
    speakerId,
    speakerIds,
    speakerDisplay,
    probability: Number(tr.probability),
    randomRoll: undefined,
  };
  let post = native.decidePostSpeaker(postInput);
  if (post.action === 'need_directed_at_ai') {
    postInput.directedAtAi = isDirectedAtAi(plainContent);
    post = native.decidePostSpeaker(postInput);
  }
  if (post.action === 'need_random') {
    postInput.randomRoll = random();
    post = native.decidePostSpeaker(postInput);
  }
  return post.reason ?? null;
}
