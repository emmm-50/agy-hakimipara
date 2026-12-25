import { createRequire } from 'node:module';
import { blocksToText } from '../../src/turn-collector.js';

export { blocksToText, unwrap } from '../../src/turn-collector.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

function toUtf16(text) {
  const units = new Array(text.length);
  for (let i = 0; i < text.length; i += 1) {
    units[i] = text.charCodeAt(i);
  }
  return units;
}

function fromUtf16(units) {
  const len = units.length;
  if (len === 0) return '';
  if (len <= 0x8000) return String.fromCharCode(...units);
  let out = '';
  for (let i = 0; i < len; i += 0x8000) {
    out += String.fromCharCode(...units.slice(i, i + 0x8000));
  }
  return out;
}

/** 在会话事件流里收集一次 turn 的 assistant 文本（按 turn 分组）。 */
export function createTurnCollector() {
  const keys = new Map();
  const collector = new native.NativeTurnCollector();
  let nextId = 0;

  function allocId() {
    while (collector.has(nextId)) {
      nextId = (nextId + 1) >>> 0;
    }
    const id = nextId;
    nextId = (nextId + 1) >>> 0;
    return id;
  }

  return {
    push(event) {
      if (event.type === 'turn/start') {
        const turn = event.data.turn;
        let id = keys.get(turn);
        if (id === undefined) {
          id = allocId();
          keys.set(turn, id);
        }
        collector.start(id);
        return null;
      }
      if (event.type === 'tool/call' || event.type === 'tool/result') {
        // 工具前的过渡语不能当成最终答复，即便工具后没有正文。
        const id = keys.get(event.data.turn);
        if (id !== undefined) collector.onTool(id);
        return null;
      }
      if (event.type === 'assistant/message') {
        const id = keys.get(event.data.turn);
        if (id === undefined || !collector.has(id)) return null;
        const text = blocksToText(event.data.message?.content);
        collector.onMessage(id, toUtf16(text), Boolean(text.trim()));
        return null;
      }
      if (event.type === 'turn/end') {
        const turn = event.data.turn;
        const id = keys.get(turn);
        keys.delete(turn);
        if (id === undefined) return null;
        const ended = collector.end(id);
        if (!ended) return null;
        return {
          turn,
          reason: event.data.reason,
          text: fromUtf16(ended.textUnits),
          finalText: fromUtf16(ended.finalTextUnits),
        };
      }
      return null;
    },
    has(turn) {
      const id = keys.get(turn);
      return id !== undefined && collector.has(id);
    },
    size() {
      return collector.size();
    },
  };
}
