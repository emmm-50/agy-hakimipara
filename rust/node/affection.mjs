import { createRequire } from 'node:module';
import {
  AFFECTION_MIN,
  AFFECTION_MAX,
  AFFECTION_STAGES,
  DEFAULT_AFFECTION_CONFIG,
  normalizeAffectionConfig,
  computeAffectionBarPercent,
  getAffectionBeijingDate,
  formatAffectionAttitudeLine,
} from '../../src/affection-system.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export {
  AFFECTION_MIN,
  AFFECTION_MAX,
  AFFECTION_STAGES,
  DEFAULT_AFFECTION_CONFIG,
  normalizeAffectionConfig,
  computeAffectionBarPercent,
  getAffectionBeijingDate,
  formatAffectionAttitudeLine,
};

export function roundAffectionScore(val) {
  return native.roundAffectionScore(Number(val));
}

export function resolveAffectionStage(rawScore = 0) {
  return AFFECTION_STAGES[native.resolveAffectionStageIndex(Number(rawScore))];
}

export function computeDampedAffectionDelta({
  currentScore = 0,
  rawDelta = 0,
  config = DEFAULT_AFFECTION_CONFIG,
  dailyNegativeCount = 0,
  dailyNegativeDropUsed = 0,
  isFriendlyBanter = false,
} = {}) {
  const cfg = normalizeAffectionConfig(config);
  const res = native.computeDampedAffectionDelta({
    currentScore: Number(currentScore),
    rawDelta: Number(rawDelta),
    maxStepGain: cfg.maxStepGain,
    maxStepDrop: cfg.maxStepDrop,
    highDamperThreshold: cfg.highDamperThreshold,
    highDamperMultiplier: cfg.highDamperMultiplier,
    negativeSpiralLimit: cfg.negativeSpiralLimit,
    negativeSpiralDecay: cfg.negativeSpiralDecay,
    dailyMaxDrop: cfg.dailyMaxDrop,
    dailyNegativeCount: Number(dailyNegativeCount),
    dailyNegativeDropUsed: Number(dailyNegativeDropUsed),
    isFriendlyBanter: Boolean(isFriendlyBanter),
  });

  return {
    rawDelta: res.rawDelta,
    appliedDelta: res.appliedDelta,
    beforeScore: res.beforeScore,
    afterScore: res.afterScore,
    beforeStage: AFFECTION_STAGES[res.beforeStageIndex],
    afterStage: AFFECTION_STAGES[res.afterStageIndex],
    stageChanged: res.stageChanged,
    damped: res.damped,
    damperNotes: res.damperNotes,
  };
}
