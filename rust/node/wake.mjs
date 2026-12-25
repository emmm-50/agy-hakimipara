import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

const defaults = native.messageMergeDefaults();
export const DEFAULT_MESSAGE_MERGE_WAIT_MS = defaults.waitMs;
export const DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS = defaults.maxWaitMs;

const optNum = (value) => (value == null ? undefined : Number(value));

export function normalizeMessageMergeConfig(wakeCfg = {}) {
  const src = wakeCfg && typeof wakeCfg === 'object' ? wakeCfg : {};
  return native.normalizeMessageMergeConfig(
    src.messageMergeEnabled !== false,
    Number(src.messageMergeWaitMs),
    Number(src.messageMergeMaxWaitMs),
  );
}

export function shouldApplyMessageMerge(reason) {
  return native.shouldApplyMessageMerge(String(reason ?? '').trim());
}

export function computeMessageMergeDelay({
  nowMs = Date.now(),
  firstMessageAt = 0,
  waitMs = DEFAULT_MESSAGE_MERGE_WAIT_MS,
  maxWaitMs = DEFAULT_MESSAGE_MERGE_MAX_WAIT_MS,
  deadlineAt = Infinity,
} = {}) {
  return native.computeMessageMergeDelay({
    nowMs: Number(nowMs),
    firstMessageAt: Number(firstMessageAt),
    waitMs: Number(waitMs),
    maxWaitMs: Number(maxWaitMs),
    deadlineAt: Number(deadlineAt),
  });
}

export function takeSpeakerWakeChance(st, probability, { now, waitMs, maxWaitMs, random = Math.random }) {
  const batch = st?.speakerWakeBatch;
  const plan = native.planSpeakerWakeChance({
    probability: Number(probability),
    hasBatch: Boolean(batch),
    batchStart: batch ? Number(batch.start) : 0,
    batchUntil: batch ? Number(batch.until) : 0,
    hasPendingWakeTimer: Boolean(batch && st.pendingWakeTimer),
    now: Number(now),
    waitMs: Number(waitMs),
    maxWaitMs: Number(maxWaitMs),
  });
  if (plan.action === 'skip') return false;
  if (plan.action === 'extend') {
    batch.until = plan.until;
    return false;
  }
  st.speakerWakeBatch = { start: plan.start, until: plan.until };
  return random() < plan.threshold;
}

export function recordSpeakerSilence(activity, now = Date.now()) {
  const outcome = native.recordSpeakerSilence(
    {
      hasSilent: Boolean(activity?.silent),
      silent: Number(activity?.silent),
      wakeAt: Number(activity?.wakeAt),
      decayUntil: optNum(activity?.decayUntil),
    },
    Number(now),
  );
  activity.silent = outcome.silent;
  if (outcome.decayAction === 'set') activity.decayUntil = outcome.decayUntil;
  else if (outcome.decayAction === 'delete') delete activity.decayUntil;
}

export function speakerWakePolicy(wake, speakerId, activity, lastSent, now = Date.now(), related = false, warmAt = lastSent) {
  const res = native.speakerWakePolicy({
    baseProbability: Number(wake.speakerProbabilities?.[speakerId]),
    relatedProbability: optNum(wake.speakerRelatedProbabilities?.[speakerId]),
    relatedColdProbability: optNum(wake.speakerRelatedColdProbabilities?.[speakerId]),
    coldProbabilityForSpeaker: optNum(wake.speakerColdProbabilities?.[speakerId]),
    coldProbabilityDefault: optNum(wake.speakerColdProbability),
    warmWindowMs: Number(wake.speakerWarmWindowMs),
    cooldownMs: optNum(wake.speakerCooldownMs),
    coldCooldownMs: optNum(wake.speakerColdCooldownMs),
    activityRelatedAt: Number(activity?.relatedAt),
    activityWakeAt: Number(activity?.wakeAt),
    activityHasSilent: Boolean(activity?.silent),
    activitySilent: Number(activity?.silent),
    activityDecayUntil: optNum(activity?.decayUntil),
    lastSent: Number(lastSent),
    now: Number(now),
    related: Boolean(related),
    warmAt: Number(warmAt),
  });
  return res ?? null;
}
