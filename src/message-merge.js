/**
 * 对话合并（滑动防抖等待）纯逻辑工具 (src/message-merge.js)
 *
 * 收到消息后不立刻唤醒 AI，而是进入可配置的等待期；期间陆续发来的多条消息
 * 会滑动顺延（受最长总等待上限约束），待对方说完停顿后再合并进同一次唤醒，
 * 既防止拆开刷屏，也明显节省每轮调用与上下文开销。
 */

export const DEFAULT_MESSAGE_MERGE_WAIT_MS = 2000;
export const DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS = 10000;

/** 系统/定时/即时类唤醒原因不参与对话合并防抖等待 */
const IMMEDIATE_WAKE_REASON_RE = /^(?:bootstrap|admin|reminder|proactiveCheck|timeout|replyCheck|fact_check|trpg_crit|group_increase)\b/i;

/**
 * 归一化对话合并配置，确保等待期与最长等待上限处于安全范围。
 * @param {Record<string, any>} [wakeCfg]
 * @returns {{ enabled: boolean, waitMs: number, maxWaitMs: number }}
 */
export function normalizeMessageMergeConfig(wakeCfg = {}) {
  const src = wakeCfg && typeof wakeCfg === 'object' ? wakeCfg : {};
  const enabled = src.messageMergeEnabled !== false;
  const rawWait = Number(src.messageMergeWaitMs);
  const waitMs = Number.isFinite(rawWait)
    ? Math.min(30000, Math.max(500, Math.round(rawWait)))
    : DEFAULT_MESSAGE_MERGE_WAIT_MS;
  const minMaxWait = Math.max(waitMs, 1000);
  const rawMax = Number(src.messageMergeMaxWaitMs);
  const maxWaitMs = Number.isFinite(rawMax)
    ? Math.min(60000, Math.max(minMaxWait, Math.round(rawMax)))
    : Math.min(60000, Math.max(minMaxWait, DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS));
  return { enabled, waitMs, maxWaitMs };
}

/**
 * 判断该唤醒原因是否属于普通聊天的消息触发（应当应用对话合并防抖）。
 * @param {string} [reason]
 * @returns {boolean}
 */
export function shouldApplyMessageMerge(reason) {
  const clean = String(reason ?? '').trim();
  if (!clean) return false;
  return !IMMEDIATE_WAKE_REASON_RE.test(clean);
}

/**
 * 计算滑动防抖顺延后的等待毫秒数，保证总等待时间不会突破 maxWaitMs。
 * @param {{ nowMs?: number, firstMessageAt?: number, waitMs?: number, maxWaitMs?: number, deadlineAt?: number }} [params]
 * @returns {{ delayMs: number, reset: boolean, capped: boolean }}
 */
export function computeMessageMergeDelay({
  nowMs = Date.now(),
  firstMessageAt = 0,
  waitMs = DEFAULT_MESSAGE_MERGE_WAIT_MS,
  maxWaitMs = DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
  deadlineAt = Infinity,
} = {}) {
  const cleanWait = Math.max(500, Math.round(Number(waitMs) || DEFAULT_MESSAGE_MERGE_WAIT_MS));
  const cleanMax = Math.max(cleanWait, Math.round(Number(maxWaitMs) || DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS));
  const firstAt = Number(firstMessageAt) || 0;
  const elapsed = firstAt > 0 ? Math.max(0, Number(nowMs) - firstAt) : 0;
  const remainingCap = Math.max(0, Math.min(cleanMax - elapsed, deadlineAt - nowMs));
  if (remainingCap <= 50) {
    return { delayMs: 0, reset: false, capped: true };
  }
  return {
    delayMs: Math.min(cleanWait, remainingCap),
    reset: true,
    capped: remainingCap < cleanWait,
  };
}

/** One draw per conversation batch, including batches that miss and never schedule a wake. */
export function takeSpeakerWakeChance(st, probability, { now, waitMs, maxWaitMs, random = Math.random }) {
  if (!(probability > 0)) return false;
  const batch = st.speakerWakeBatch;
  if (batch && (st.pendingWakeTimer || now < batch.until)) {
    batch.until = Math.min(batch.start + maxWaitMs, now + waitMs);
    return false;
  }
  st.speakerWakeBatch = { start: now, until: now + waitMs };
  return random() < Math.min(1, probability);
}

const SILENCE_WINDOW_MS = 30 * 60_000;

function activeSilenceStreak(activity, now) {
  if (!activity?.silent) return 0;
  // 单次潜水仍按上次唤醒过期。进入衰减后只认第二次潜水时确定的截止时间。
  const until = activity.silent === 1 ? activity.wakeAt + SILENCE_WINDOW_MS : activity.decayUntil;
  return now < until ? activity.silent : 0;
}

export function recordSpeakerSilence(activity, now = Date.now()) {
  // 推理期间也可能跨过截止时间，完成时重新判断。
  activity.silent = Math.min(3, activeSilenceStreak(activity, now) + 1);
  if (activity.silent === 2) activity.decayUntil = now + SILENCE_WINDOW_MS;
  if (activity.silent === 1) delete activity.decayUntil;
}

// 只对本人概率唤醒的明确潜水退避。别人提及、引用此人走独立的冷却。
export function speakerWakePolicy(wake, speakerId, activity, lastSent, now = Date.now(), related = false) {
  const base = Number(wake.speakerProbabilities?.[speakerId]);
  if (!Number.isFinite(base) || base <= 0) return null;
  const warm = lastSent > 0 && now - lastSent < Number(wake.speakerWarmWindowMs);
  const normalCooldown = Math.max(0, Number(wake.speakerCooldownMs ?? 90000));
  const cold = wake.speakerColdProbabilities?.[speakerId] ?? wake.speakerColdProbability ?? base;
  const useCold = !warm && Number(wake.speakerWarmWindowMs) > 0;
  let probability = Math.min(1, Number(useCold ? cold : base));
  let cooldownMs = useCold ? Number(wake.speakerColdCooldownMs ?? normalCooldown) : normalCooldown;
  const last = Number(related ? activity?.relatedAt : activity?.wakeAt) || 0;
  const streak = !related && last > lastSent ? activeSilenceStreak(activity, now) : 0;
  if (streak >= 2) {
    probability = Math.min(probability, streak >= 3 ? 0.10 : 0.25);
    cooldownMs = Math.max(cooldownMs, (streak >= 3 ? 10 : 5) * 60000);
  }
  if (!(probability > 0) || (last && now - last < cooldownMs)) return null;
  return { probability, streak, warm };
}
