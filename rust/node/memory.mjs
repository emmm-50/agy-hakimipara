// Explicit local memory entry point. Importing this module starts no services.
import { createSharedMemoryStore as sharedStore } from '../../src/shared-memory.js';
import { createSqliteMemoryEngine as sqliteEngine } from '../../src/memory-sqlite.js';
import { createSemanticAuxClient as semanticClient } from '../../src/semantic-backend.js';
import { buildPrivateCrossGroupMemory as crossGroup } from '../../src/bm25-search.js';
import * as defaults from './index.mjs';
import { computeLocalSemanticVector } from './local-vector.mjs';
import { computeDampedAffectionDelta } from './affection.mjs';

export * from './index.mjs';
export { computeLocalSemanticVector, computeDampedAffectionDelta };

export function createSharedMemoryStore({ memoryOps, ...options } = {}) {
  return sharedStore({ ...options, memoryOps: { ...defaults, ...memoryOps } });
}

export function createSqliteMemoryEngine({ memoryOps, ...options } = {}) {
  return sqliteEngine({ ...options, memoryOps: { ...defaults, computeDampedAffectionDelta, ...memoryOps } });
}

export function createSemanticAuxClient({ localVector = computeLocalSemanticVector, ...options } = {}) {
  return semanticClient({ ...options, localVector });
}

export function buildPrivateCrossGroupMemory(options, memoryOps) {
  return crossGroup(options, { ...defaults, ...memoryOps });
}
