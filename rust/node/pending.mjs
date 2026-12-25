import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function makeValueIdAssigner() {
  const seen = new Map();
  let nextId = 0;
  return (value) => {
    if (typeof value === 'number' && Number.isNaN(value)) {
      return nextId++;
    }
    let id = seen.get(value);
    if (id === undefined) {
      id = nextId++;
      seen.set(value, id);
    }
    return id;
  };
}

export function wakePriorityV2(reason) {
  return native.wakePriority(String(reason ?? ''));
}

export function isDirectedWakeReason(reason) {
  return native.isDirectedWakeReason(String(reason ?? ''));
}

export function isTimerWakeReason(reason) {
  return native.isTimerWakeReason(String(reason ?? ''));
}

export function rememberPendingWakeV2(st, reason, seq) {
  const items = (st.pendingWakeReasons ??= []);
  const idOf = makeValueIdAssigner();
  const existing = new Array(items.length);
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i];
    existing[i] = {
      reason: String(item.reason ?? ''),
      key: `${idOf(item.reason)}:${idOf(item.seq)}`,
    };
  }
  const candidate = {
    reason: String(reason ?? ''),
    key: `${idOf(reason)}:${idOf(seq)}`,
  };
  const decision = native.planRememberPendingWake(existing, candidate);
  if (!decision.appended) return;
  items.push({ reason, seq });
  if (decision.dropIndex >= 0) {
    items.splice(decision.dropIndex, 1);
  }
}

export function takePendingWakeV2(st, isRelevant) {
  const items = st?.pendingWakeReasons;
  if (!Array.isArray(items) || !items.length) return null;
  const checkRelevant = typeof isRelevant === 'function' ? isRelevant : () => true;
  while (items.length) {
    const reasons = new Array(items.length);
    for (let i = 0; i < items.length; i += 1) {
      reasons[i] = String(items[i].reason ?? '');
    }
    const index = native.selectHighestPendingWake(reasons);
    if (index < 0 || index >= items.length) return null;
    const [item] = items.splice(index, 1);
    if (checkRelevant(st, item.reason, item.seq)) {
      return item;
    }
  }
  return null;
}
