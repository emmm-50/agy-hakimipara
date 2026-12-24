// Adapted from LeisureLake/agy-hakimipara 3eb4c873 src/mux-queue.js (see LICENSE and NOTICE.md).

// Only a cumulative update can supersede its immediate predecessor.
function supersedes(prev, next) {
  if (prev?.type !== 'session/event' || next?.type !== 'session/event'
    || prev.event?.type !== 'assistant/text_delta' || next.event?.type !== 'assistant/text_delta') return false;
  const a = prev.event.data, b = next.event.data;
  return Number.isSafeInteger(a?.turn) && Number.isSafeInteger(a.step)
    && a.turn === b?.turn && a.step === b.step
    && typeof a.fullText === 'string' && a.fullText.length > 0
    && typeof b.fullText === 'string' && b.fullText.startsWith(a.fullText);
}

export function createMuxQueue(consume, { maxBacklog, burstReserve = 0, onError }) {
  const cap = Math.max(16, Math.round(Number(maxBacklog) || 512));
  const lanes = new Map();
  let pending = 0;
  const reserve = Math.min(cap, 128, Math.max(0, Math.floor(burstReserve) || 0));
  let resume, waiting;
  // Read ahead only when one stalled session owns most of the backlog.
  // Other sessions can still make progress within this bounded window.
  // Keep bounded backpressure for non-replaceable events. Resume below the
  // high watermark without waiting for the slow session to drain completely.
  function waitForCapacity() {
    if (pending < cap * 3) return null;
    if (waiting) return waiting;
    if (pending < cap * 3 + reserve) {
      for (const lane of lanes.values()) {
        if (lane.queue.length - lane.head >= cap * 2) return null;
      }
    }
    waiting = new Promise(resolve => { resume = resolve; });
    return waiting;
  }
  async function drain(key, lane) {
    try {
      while (lane.head < lane.queue.length) {
        const item = lane.queue[lane.head];
        lane.queue[lane.head++] = null;
        if (lane.head >= 64 && lane.head * 2 >= lane.queue.length) {
          lane.queue = lane.queue.slice(lane.head);
          lane.head = 0;
        }
        pending--;
        if (resume && pending <= cap * 2) {
          resume();
          resume = waiting = null;
        }
        try { await consume(item.envelope); }
        catch (error) { onError(key, error); }
      }
    } finally {
      lanes.delete(key);
    }
  }
  function enqueue(envelope) {
    const frame = envelope?.payload;
    const key = frame?.sessionId ? String(frame.sessionId) : '__global__';
    let lane = lanes.get(key);
    if (!lane) {
      lane = { queue: [], head: 0, drainPromise: null };
      lanes.set(key, lane);
    }
    if (frame?.sessionId && lane.queue.length - lane.head >= Math.min(8, cap)
      && supersedes(lane.queue.at(-1).envelope.payload, frame)) {
      lane.queue.at(-1).envelope = envelope;
      return lane;
    }
    lane.queue.push({ envelope });
    pending++;
    lane.drainPromise ??= drain(key, lane);
    return lane;
  }
  async function flushAll() {
    while (lanes.size) await Promise.allSettled(Array.from(lanes.values(), lane => lane.drainPromise));
  }
  return { enqueue, flushAll, waitForCapacity };
}
