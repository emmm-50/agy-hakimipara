import { createRequire } from 'node:module';
import {
  DEFAULT_SILENCE_JUDGE_CONFIG,
  normalizeSilenceJudgeConfig,
  createSilenceJudge as createJsSilenceJudge,
} from '../../src/silence-judge.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export { DEFAULT_SILENCE_JUDGE_CONFIG, normalizeSilenceJudgeConfig };

function evaluateDecisionNative({ text, reason, recentSelf, mode, threshold }) {
  return native.evaluateSilenceDecision(text, reason, recentSelf, mode, threshold);
}

export function createSilenceJudge(initialConfig = DEFAULT_SILENCE_JUDGE_CONFIG) {
  return createJsSilenceJudge(initialConfig, evaluateDecisionNative);
}
