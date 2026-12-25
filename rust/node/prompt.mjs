import { createRequire } from 'node:module';
import {
  PROMPT_AUDIT_LABELS,
  createPromptAuditStore as createJsPromptAuditStore,
} from '../../src/prompt-audit.js';

const native = createRequire(import.meta.url)('./target/release/hakimi_bm25.node');

const SECTION_ENTRIES = Object.entries(PROMPT_AUDIT_LABELS);
const SECTION_INDEX = new Map(SECTION_ENTRIES.map(([id], index) => [id, index]));

export { PROMPT_AUDIT_LABELS };

export function estimatePromptTokens(text) {
  return native.estimatePromptTokens(String(text ?? ''));
}

function auditSectionsNative(rawMap) {
  const inputs = SECTION_ENTRIES.map(([id]) => {
    const val = rawMap[id];
    if (typeof val === 'number' && Number.isFinite(val)) {
      return { isNumeric: true, text: '', numericChars: val };
    }
    return { isNumeric: false, text: String(val ?? ''), numericChars: 0 };
  });

  const result = native.auditPromptSections(inputs);
  const breakdown = result.breakdown.map((item) => {
    const [id, label] = SECTION_ENTRIES[item.index];
    return {
      id,
      label,
      chars: item.chars,
      tokens: item.tokens,
      pct: item.pct,
    };
  });

  let topSection = null;
  if (result.hasTopSection) {
    const [id, label] = SECTION_ENTRIES[result.topIndex];
    topSection = {
      id,
      label,
      pct: result.topPct,
      tokens: result.topTokens,
    };
  }

  return {
    totalChars: result.totalChars,
    totalTokens: result.totalTokens,
    topSection,
    breakdown,
  };
}

function aggregateBreakdownNative(list) {
  const entries = list.map((entry) => {
    const sections = [];
    for (const item of entry.breakdown) {
      const index = SECTION_INDEX.get(item.id);
      if (index !== undefined) {
        sections.push({
          index,
          chars: item.chars,
          tokens: item.tokens,
        });
      }
    }
    return {
      totalTokens: entry.totalTokens,
      sections,
    };
  });

  return native.aggregatePromptAudit(SECTION_ENTRIES.length, entries).map((row) => {
    const [id, label] = SECTION_ENTRIES[row.index];
    return {
      id,
      label,
      avgChars: row.avgChars,
      avgTokens: row.avgTokens,
      avgPct: row.avgPct,
    };
  });
}

export function createPromptAuditStore({ maxEntries = 40 } = {}) {
  return createJsPromptAuditStore({
    maxEntries,
    auditSections: auditSectionsNative,
    aggregateBreakdown: aggregateBreakdownNative,
  });
}
