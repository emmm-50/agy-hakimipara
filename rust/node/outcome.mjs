import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

export function shouldConsiderDirectReply(opts = {}) {
  const input = opts && typeof opts === 'object' ? opts : {};
  return native.shouldConsiderDirectReply({
    currentMode: typeof input.currentMode === 'string' ? input.currentMode : '',
    directReplyEnabled: input.directReplyEnabled === true,
    completed: input.completed === true,
    key: input.key ? String(input.key) : '',
    isSilentTurn: Boolean(input.isSilentTurn),
    sendToolSucceeded: Boolean(input.sendToolSucceeded),
    hadExplicitMarkRead: Boolean(input.hadExplicitMarkRead),
    hadExplicitWakeConfig: Boolean(input.hadExplicitWakeConfig),
    finalText: String(input.finalText ?? '').trim(),
  });
}

export function planTurnOutcome(opts = {}) {
  const input = opts && typeof opts === 'object' ? opts : {};
  return native.planTurnOutcome({
    currentMode: typeof input.currentMode === 'string' ? input.currentMode : '',
    key: input.key ? String(input.key) : '',
    isSilentTurn: Boolean(input.isSilentTurn),
    completed: input.completed === true,
    turnStart: Number(input.turnStart ?? 0),
    sendToolSucceeded: Boolean(input.sendToolSucceeded),
    directHandled: Boolean(input.directHandled),
    directReplied: Boolean(input.directReplied),
    lastActionAt: Number(input.lastActionAt),
    lastAiReplyAt: Number(input.lastAiReplyAt),
    noActionCount: Number(input.noActionCount),
    noActionLimit: Number(input.noActionLimit),
    now: Number(input.now),
  }) ?? null;
}
