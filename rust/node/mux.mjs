// Adapted from LeisureLake/agy-hakimipara 3eb4c873 src/mux-queue.js (see LICENSE and NOTICE.md).
import { createRequire } from 'node:module';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function extractDelta(frame) {
  if (frame?.type !== 'session/event' || frame.event?.type !== 'assistant/text_delta') return null;
  const data = frame.event.data;
  if (!Number.isSafeInteger(data?.turn) || !Number.isSafeInteger(data.step)) return null;
  if (typeof data.fullText !== 'string' || data.fullText.length === 0) return null;
  return { turn: data.turn || 0, step: data.step || 0, fullText: data.fullText };
}

export function createMuxQueue(consume, { maxBacklog, burstReserve = 0, onError }) {
  const queue = new native.MuxQueue(Number(maxBacklog), Number(burstReserve));
  const lanes = new Map();
  const envelopes = new Map();
  let nextLaneId = 1;
  let resume = null;
  let waiting = null;

  function resolveWaiter(shouldResume) {
    if (shouldResume && resume) {
      const resolve = resume;
      resume = null;
      waiting = null;
      resolve();
    }
  }

  function waitForCapacity() {
    if (!queue.shouldWait()) return null;
    if (!waiting) {
      waiting = new Promise((resolve) => { resume = resolve; });
    }
    return waiting;
  }

  async function drain(key, lane) {
    try {
      while (true) {
        const next = queue.dequeue(lane.id);
        if (!next) break;
        const envelope = envelopes.get(next.id);
        envelopes.delete(next.id);
        resolveWaiter(next.shouldResume);
        try { await consume(envelope); }
        catch (error) { onError(key, error); }
      }
    } finally {
      const finished = queue.finishLane(lane.id);
      for (const id of finished.dropped) envelopes.delete(id);
      if (lanes.get(key) === lane) lanes.delete(key);
      resolveWaiter(finished.shouldResume);
    }
  }

  function enqueue(envelope) {
    const frame = envelope?.payload;
    const hasSession = Boolean(frame?.sessionId);
    const key = hasSession ? String(frame.sessionId) : '__global__';
    const delta = extractDelta(frame);
    let lane = lanes.get(key);
    if (!lane) {
      lane = { id: nextLaneId++, drainPromise: null };
      lanes.set(key, lane);
    }
    let replaceId = null;
    if (delta && hasSession) {
      const candidateId = queue.coalesceCandidate(lane.id, delta.turn, delta.step);
      if (candidateId !== null) {
        const prevText = envelopes.get(candidateId)?.payload?.event?.data?.fullText;
        if (typeof prevText === 'string' && delta.fullText.startsWith(prevText)) {
          replaceId = candidateId;
        }
      }
    }
    const res = queue.enqueue(lane.id, delta?.turn ?? null, delta?.step ?? null, replaceId);
    envelopes.set(res.id, envelope);
    if (res.startDrain) {
      lane.drainPromise = drain(key, lane);
    }
  }

  async function flushAll() {
    while (lanes.size) {
      await Promise.allSettled(Array.from(lanes.values(), (lane) => lane.drainPromise));
    }
  }

  return { enqueue, flushAll, waitForCapacity };
}
