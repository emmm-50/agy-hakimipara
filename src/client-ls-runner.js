/**
 * Antigravity 客户端内置 Language Server 原生会话驱动 (src/client-ls-runner.js)
 *
 * 无需安装外部 `agy` CLI，直接复用正在运行的 Google Antigravity 桌面客户端（兼容 Antigravity 2.0 与 Antigravity IDE）：
 * 1. 自动从 `~/.gemini/{antigravity,antigravity-ide}/daemon/*.json` 或 Sidecar 环境变量发现本地 Language Server，
 *    并对 `GetWorkspaceInfos` 返回结构做严格协议防伪校验（拦截 Windows PID/动态端口复用导致的 HTTP 200 假阳性）；
 * 2. 三级自愈会话创建：优先通过 `ConversationService/CreateConversation`（内置 `unknown model` 自动降级重试与多字段 ID 提取），
 *    若遇旧版客户端未实现 `ConversationService` 或返回空对象，自动无缝回退底层 `StartCascade` + `SendUserCascadeMessage`；
 * 3. 自动将猫猫会话标记 `archived: true` 静默归档，避免刷屏客户端左侧边栏；
 * 4. 双栈实时增量解析：优先读取 `brain/<conversationId>/.system_generated/logs/transcript_full.jsonl`，
 *    无磁盘日志版本自动回退 `GetCascadeTrajectory` 内存轨迹，完整推送思考流、MCP 工具调用与 Token 消耗。
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { SANDBOX_PROMPT_MARKER } from '../hooks/client-guard.mjs';
import { agyPromptTokens, normalizeAgyUsage } from './core/agy-usage.js';

const DAEMON_PRODUCT_DIRS = ['antigravity', 'antigravity-ide'];

let cachedEndpoint = null;
let cachedHomeDir = '';
let cachedAt = 0;
const ENDPOINT_TTL_MS = 15_000;

let cachedProbedModels = null;
let cachedDefaultModelOrAlias = null;
let cachedProbedAddress = '';
let cachedProbedAt = 0;
const PROBED_MODELS_TTL_MS = 5 * 60_000;

function isPidAlive(pid) {
  const n = Number(pid);
  if (!Number.isInteger(n) || n <= 0) return true;
  try {
    process.kill(n, 0);
    return true;
  } catch (err) {
    return err?.code === 'EPERM';
  }
}

export async function callClientLsRpc(endpoint, serviceMethod, body = {}, timeoutMs = 15_000, fetchImpl = fetch) {
  const addr = String(endpoint?.address || '').trim();
  const csrf = String(endpoint?.csrfToken || '').trim();
  if (!addr) throw new Error('未检测到运行中的 Google Antigravity 客户端 Language Server');

  const url = addr.startsWith('http://') || addr.startsWith('https://')
    ? `${addr.replace(/\/+$/, '')}/${serviceMethod}`
    : `http://${addr}/${serviceMethod}`;

  const res = await fetchImpl(url, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'Connect-Protocol-Version': '1',
      ...(csrf ? { 'x-antigravity-csrf-token': csrf, 'x-codeium-csrf-token': csrf } : {}),
    },
    body: JSON.stringify(body ?? {}),
    signal: AbortSignal.timeout(timeoutMs),
  });

  const text = await res.text();
  const trimmed = String(text || '').trim();
  let parsed = null;
  let jsonParseFailed = false;
  if (!trimmed) {
    parsed = {};
  } else {
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      jsonParseFailed = true;
      parsed = { raw: trimmed };
    }
  }

  if (!res.ok) {
    const rawErrObj = (parsed?.error && typeof parsed.error === 'object') ? parsed.error : null;
    const msg = parsed?.message || rawErrObj?.message || (typeof parsed?.error === 'string' ? parsed.error : '') || trimmed || `HTTP ${res.status}`;
    const err = new Error(`Client LS RPC ${serviceMethod} failed (${res.status}): ${msg}`);
    err.status = res.status;
    err.code = parsed?.code || rawErrObj?.code || '';
    throw err;
  }

  // 严格拦截动态端口被其他本地 HTTP 服务（如 SPA 静态页返回 200 HTML）复用时的非 JSON 假成功
  const contentType = String(res.headers?.get?.('content-type') || '').toLowerCase();
  if (jsonParseFailed || contentType.includes('text/html') || !parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    const snippet = trimmed.slice(0, 120).replace(/\s+/g, ' ');
    const err = new Error(`Client LS RPC ${serviceMethod} returned non-JSON payload: ${snippet || '<invalid>'}`);
    err.status = 502;
    err.code = 'invalid_ls_payload';
    throw err;
  }

  return parsed;
}

function isValidWorkspaceInfosPayload(ws) {
  if (!ws || typeof ws !== 'object' || Array.isArray(ws) || Object.prototype.hasOwnProperty.call(ws, 'raw')) {
    return false;
  }
  return Array.isArray(ws.workspaceInfos)
    || typeof ws.homeDirPath === 'string'
    || typeof ws.homeDirUri === 'string'
    || typeof ws.geminiDirUri === 'string';
}

/**
 * 从各种客户端版本可能返回的会话对象结构中提取有效会话 / Cascade ID。
 */
export function extractConversationId(payload) {
  if (!payload || typeof payload !== 'object') return '';
  const candidates = [
    payload?.conversation?.id,
    payload?.conversation?.conversationId,
    payload?.conversation?.cascadeId,
    payload?.id,
    payload?.conversationId,
    payload?.cascadeId,
    payload?.trajectory?.cascadeId,
    payload?.trajectory?.trajectoryId,
  ];
  for (const val of candidates) {
    if (typeof val === 'string') {
      const s = val.trim();
      if (s && s.length <= 160 && !/\s/.test(s)) return s;
    }
  }
  return '';
}

/**
 * 解析 CreateConversation 报错文本中由客户端服务端返回的权威 `available models: ...` 列表。
 */
export function parseAvailableModelsFromError(errMessage) {
  const msg = String(errMessage || '');
  const match = msg.match(/available models:\s*([^\n(]+)/i);
  if (!match) return [];
  const seen = new Set();
  const out = [];
  for (const raw of match[1].split(',')) {
    const id = raw.trim();
    if (!id || !/^[A-Za-z0-9._:/-]+$/.test(id)) continue;
    if (id.toLowerCase() === 'gemini-pro-orchestrator-argon') continue;
    if (/-tiered-(?:low|medium|high|xhigh|max)$/i.test(id)) continue;
    if (seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

/**
 * 将模型 ID 美化为可读标题（供免 CLI 模式下动态探测到的公开版/新版模型卡片展示）。
 */
export function formatClientModelDisplayName(modelId) {
  const id = String(modelId || '').trim();
  const KNOWN = {
    'gemini-3.8-flash-tiered': 'Gemini 3.8 Flash',
    'gemini-3.5-flash-lite': 'Gemini 3.5 Flash Lite',
    'gemini-pro-orchestrator': 'Orchestrator (Carbon)',
    'gemini-pro-orchestrator-neon': 'Orchestrator (Neon)',
  };
  if (KNOWN[id]) return KNOWN[id];

  const effMatch = id.match(/^(.*?)-(low|medium|high|xhigh|max)$/i);
  const base = effMatch ? effMatch[1] : id;
  const eff = effMatch ? effMatch[2].toLowerCase() : '';
  const effCap = eff === 'xhigh' ? 'XHigh' : (eff ? eff[0].toUpperCase() + eff.slice(1) : '');

  let pretty = base
    .replace(/^claude-(opus|sonnet|haiku)-(\d+)-(\d+)$/i, (_, fam, maj, min) => `Claude ${fam[0].toUpperCase() + fam.slice(1)} ${maj}.${min}`)
    .replace(/^gemini-(\d+(?:\.\d+)?)-([a-z0-9-]+)$/i, (_, ver, rest) => {
      const words = rest.split('-').map((w) => w ? w[0].toUpperCase() + w.slice(1) : '').join(' ');
      return `Gemini ${ver} ${words}`;
    });
  if (pretty === base) {
    pretty = base
      .split('-')
      .map((w) => (w.toLowerCase() === 'gpt' || w.toLowerCase() === 'oss') ? w.toUpperCase() : (w ? w[0].toUpperCase() + w.slice(1) : ''))
      .join(' ');
  }
  return effCap ? `${pretty} (${effCap})` : pretty;
}

/**
 * 根据当前客户端已知的可用模型清单，将用户配置的模型归一化为客户端可接受的模型标识。
 */
export function resolveCompatibleClientLsModel(requestedModel, availableIds = []) {
  const req = String(requestedModel || '').trim();
  const hasList = Array.isArray(availableIds) && availableIds.length > 0;
  const lowerMap = new Map(hasList ? availableIds.map((id) => [id.toLowerCase(), id]) : []);

  if (!req) {
    if (hasList) {
      const nonOrch = availableIds.filter((id) => !/orchestrator/i.test(id));
      return nonOrch[0] || availableIds[0];
    }
    return 'flash';
  }
  if (req === 'flash' || req === 'pro' || req === 'flash_lite') {
    if (!hasList) return req;
    if (lowerMap.has(req)) return lowerMap.get(req);
  }

  if (hasList && lowerMap.has(req.toLowerCase())) {
    return lowerMap.get(req.toLowerCase());
  }

  // 兼容旧版 config 默认值 gemini-3.8-flash-medium / low / high
  if (/^gemini-3\.8-flash-(?:low|medium|high|xhigh)$/i.test(req)) {
    if (!hasList) return 'flash';
    if (lowerMap.has('gemini-3.8-flash-tiered')) return lowerMap.get('gemini-3.8-flash-tiered');
  }

  if (!hasList) return req;

  const lowReq = req.toLowerCase();
  const effMatch = lowReq.match(/-(low|medium|high|xhigh|max)$/);
  const wantEff = effMatch ? effMatch[1] : 'low';
  const nonOrch = availableIds.filter((id) => !/orchestrator/i.test(id));
  const pool = nonOrch.length > 0 ? nonOrch : availableIds;

  // 若列表同时存在公开版 3.1-pro 与 3-flash 路由且请求明确是高阶/轻量家族，保持标准别名兼容
  const hasGenericProAndFlash = pool.some((id) => /3\.1-pro/i.test(id)) && pool.some((id) => /3-flash/i.test(id));
  if (hasGenericProAndFlash) {
    const wantHighTier = /(?:opus|sonnet|pro|neon|carbon|hydrogen|orchestrator)/i.test(lowReq) && !/flash/i.test(lowReq);
    return wantHighTier ? 'pro' : 'flash';
  }

  // 针对仅开放单一模型家族（例如仅开放 4h / gemini-4-hydrogen-*）或已下架 3.8 的账号：
  // 严格从当前账号真实拥有的 pool 中挑选最匹配的真实模型 ID，绝不盲目返回不存在的 'flash' 别名！
  const pickWithEffort = (re) => pool.find((id) => re.test(id) && id.toLowerCase().endsWith(`-${wantEff}`))
    || pool.find((id) => re.test(id) && id.toLowerCase().endsWith('-low'))
    || pool.find((id) => re.test(id) && id.toLowerCase().endsWith('-medium'))
    || pool.find((id) => re.test(id));

  if (/flash/i.test(lowReq)) {
    return pickWithEffort(/flash/i)
      || pickWithEffort(/hydrogen/i)
      || pickWithEffort(/neon/i)
      || pickWithEffort(/carbon/i)
      || pool[0];
  }
  if (/hydrogen/i.test(lowReq)) return pickWithEffort(/hydrogen/i) || pickWithEffort(/gemini/i) || pool[0];
  if (/neon/i.test(lowReq)) return pickWithEffort(/neon/i) || pickWithEffort(/hydrogen/i) || pickWithEffort(/gemini/i) || pool[0];
  if (/carbon/i.test(lowReq)) return pickWithEffort(/carbon/i) || pickWithEffort(/hydrogen/i) || pickWithEffort(/gemini/i) || pool[0];
  if (/opus/i.test(lowReq)) return pickWithEffort(/opus/i) || pickWithEffort(/sonnet/i) || pool[0];
  if (/sonnet/i.test(lowReq)) return pickWithEffort(/sonnet/i) || pickWithEffort(/opus/i) || pool[0];

  return pool.find((id) => id.toLowerCase().endsWith(`-${wantEff}`)) || pool[0];
}

function slugifyModelLabel(label) {
  return String(label || '')
    .trim()
    .toLowerCase()
    .replace(/[\(\[（【]\s*(low|medium|high|xhigh|max)\s*[\)\]）】]/gi, '-$1')
    .replace(/[^a-z0-9._-]+/g, '-')
    .replace(/-+/g, '-')
    .replace(/^-|-$/g, '');
}

/**
 * 按当前登录账号的真实订阅权限与客户端可见配置，剔除无权使用/被锁定的模型条目
 * （例如学生认证或免费档账号仅开放 4h / Gemini 4 Hydrogen 时，直接隐藏无权限的 Neon/Carbon/Claude 卡片）。
 */
export function filterAccessibleClientModels(rawConfigs = [], { userTeamsTier = '', allowedSortLabels = null } = {}) {
  const list = Array.isArray(rawConfigs) ? rawConfigs.filter((x) => x && typeof x === 'object') : [];
  if (list.length === 0) return [];

  const tier = String(userTeamsTier || '').trim();
  const sortSet = (allowedSortLabels instanceof Set && allowedSortLabels.size > 0) ? allowedSortLabels : null;
  const anyHasQuota = list.some((x) => x?.quotaInfo && typeof x.quotaInfo === 'object');

  const filtered = list.filter((item) => {
    // 1. 显式禁用、不可用、锁定或需要升级标记
    if (
      item.disabled === true
      || item.isDisabled === true
      || item.isUnavailable === true
      || item.hidden === true
      || item.locked === true
      || item.requiresUpgrade === true
      || item.isLocked === true
    ) {
      return false;
    }
    // 2. 账号订阅档位 (teamsTier) 严格匹配 allowedTiers
    if (tier && Array.isArray(item.allowedTiers) && item.allowedTiers.length > 0) {
      if (!item.allowedTiers.includes(tier)) return false;
    }
    // 3. 客户端推荐/可见菜单白名单 (clientModelSorts) 交叉核验
    const label = String(item.label || '').trim();
    if (sortSet && label && !sortSet.has(label)) {
      return false;
    }
    // 4. 若当前客户端下发了配额信息 (quotaInfo)，彻底缺失配额对象的条目视为未授权/隐藏模型
    if (anyHasQuota && (!item.quotaInfo || typeof item.quotaInfo !== 'object')) {
      return false;
    }
    return true;
  });

  // 安全兜底：极端旧版客户端若字段结构不同导致全部被滤空，则回退原列表防白屏
  return filtered.length > 0 ? filtered : list;
}

/**
 * 纯只读获取并缓存运行中客户端的模型配置表（含底层 SendUserCascadeMessage 必需的 modelOrAlias）。
 * 自动结合 GetUserStatus 的订阅档位与 clientModelSorts / disabled / quotaInfo 过滤掉当前账号无权使用的模型。
 */
async function fetchClientCascadeModelCatalog(endpoint, { force = false, fetchImpl = fetch } = {}) {
  if (!endpoint) return { models: [], defaultModelOrAlias: null };
  const now = Date.now();
  if (!force && cachedProbedModels && cachedProbedAddress === endpoint.address && (now - cachedProbedAt) < PROBED_MODELS_TTL_MS) {
    return {
      models: cachedProbedModels.map((m) => ({ ...m })),
      defaultModelOrAlias: cachedDefaultModelOrAlias,
    };
  }

  try {
    const [cfg, userRes] = await Promise.all([
      callClientLsRpc(
        endpoint,
        'exa.language_server_pb.LanguageServerService/GetCascadeModelConfigData',
        {},
        4000,
        fetchImpl
      ),
      callClientLsRpc(
        endpoint,
        'exa.language_server_pb.LanguageServerService/GetUserStatus',
        {},
        2500,
        fetchImpl
      ).catch(() => null),
    ]);

    const rawList = Array.isArray(cfg?.clientModelConfigs) ? cfg.clientModelConfigs : [];
    const userTeamsTier = String(
      userRes?.userStatus?.planStatus?.planInfo?.teamsTier
      || userRes?.planStatus?.planInfo?.teamsTier
      || ''
    ).trim();

    const sortLabels = new Set();
    if (Array.isArray(cfg?.clientModelSorts)) {
      for (const s of cfg.clientModelSorts) {
        for (const g of (Array.isArray(s?.groups) ? s.groups : [])) {
          for (const lbl of (Array.isArray(g?.modelLabels) ? g.modelLabels : [])) {
            const cleanLbl = String(lbl || '').trim();
            if (cleanLbl) sortLabels.add(cleanLbl);
          }
        }
      }
    }

    const list = filterAccessibleClientModels(rawList, {
      userTeamsTier,
      allowedSortLabels: sortLabels.size > 0 ? sortLabels : null,
    });
    const defaultMoa = (cfg?.defaultOverrideModelConfig?.modelOrAlias && typeof cfg.defaultOverrideModelConfig.modelOrAlias === 'object')
      ? cfg.defaultOverrideModelConfig.modelOrAlias
      : null;
    const seen = new Set();
    const models = [];
    for (const item of list) {
      const label = String(item?.label || '').trim();
      const rawId = String(item?.modelId || '').trim() || slugifyModelLabel(label);
      if (!rawId || !/^[A-Za-z0-9._:/-]+$/.test(rawId)) continue;
      if (rawId.toLowerCase() === 'gemini-pro-orchestrator-argon') continue;
      if (/-tiered-(?:low|medium|high|xhigh|max)$/i.test(rawId)) continue;
      if (seen.has(rawId)) continue;
      seen.add(rawId);
      const name = label || formatClientModelDisplayName(rawId);
      const modelOrAlias = (item?.modelOrAlias && typeof item.modelOrAlias === 'object') ? item.modelOrAlias : null;
      models.push({ id: rawId, name, modelOrAlias });
    }
    if (models.length > 0 || defaultMoa) {
      cachedProbedModels = models;
      cachedDefaultModelOrAlias = defaultMoa || models.find((m) => m.modelOrAlias)?.modelOrAlias || null;
      cachedProbedAddress = endpoint.address;
      cachedProbedAt = Date.now();
      return {
        models: models.map((m) => ({ ...m })),
        defaultModelOrAlias: cachedDefaultModelOrAlias,
      };
    }
  } catch {}
  return { models: [], defaultModelOrAlias: null };
}

/**
 * 为底层 SendUserCascadeMessage 解析客户端合法的 CascadeConfig（包含 plannerConfig.requestedModel）。
 * 解决 StartCascade 创建的新会话因未指定 plan_model 立即报 `Agent execution terminated due to error` 的问题。
 */
export async function buildCascadeConfigForModel(endpoint, requestedModel, { modelExplicit = false, preferDefault = false, fetchImpl = fetch } = {}) {
  let { models, defaultModelOrAlias } = await fetchClientCascadeModelCatalog(endpoint, { fetchImpl });
  const req = String(requestedModel || '').trim().toLowerCase();
  const exact = (m) => m.modelOrAlias && (
    m.id.toLowerCase() === req || slugifyModelLabel(m.name) === req || String(m.modelOrAlias.alias || '').toLowerCase() === req
  );
  let chosen = preferDefault ? null : models.find(exact);
  if (modelExplicit && !chosen) {
    ({ models, defaultModelOrAlias } = await fetchClientCascadeModelCatalog(endpoint, { force: true, fetchImpl }));
    chosen = models.find(exact);
    if (!chosen) return null;
  }

  if (!modelExplicit && !preferDefault) {
    if (!chosen && (req === 'flash' || req.includes('flash'))) {
      chosen = models.find((m) => /flash/i.test(m.id) && !/lite/i.test(m.id) && m.modelOrAlias)
        || models.find((m) => /flash/i.test(m.id) && m.modelOrAlias)
        || null;
    }
    if (!chosen && req.includes('opus')) {
      chosen = models.find((m) => /opus/i.test(m.id) && m.modelOrAlias) || null;
    }
    if (!chosen && req.includes('sonnet')) {
      chosen = models.find((m) => /sonnet/i.test(m.id) && m.modelOrAlias) || null;
    }
    if (!chosen && /(?:pro|neon|carbon|hydrogen|orchestrator)/i.test(req)) {
      const effMatch = req.match(/-(low|medium|high|xhigh|max)$/);
      const wantEff = effMatch ? effMatch[1] : 'medium';
      chosen = models.find((m) => m.id.toLowerCase().endsWith(`-${wantEff}`) && /gemini/i.test(m.id) && m.modelOrAlias)
        || models.find((m) => /(?:pro|neon|carbon|hydrogen)/i.test(m.id) && m.modelOrAlias)
        || null;
    }
  }

  const moa = chosen?.modelOrAlias || defaultModelOrAlias || models.find((m) => m.modelOrAlias)?.modelOrAlias || null;
  if (!moa) return null;

  return {
    resolvedModelId: chosen?.id || models.find((m) => m.modelOrAlias === moa)?.id || 'default',
    cascadeConfig: {
      plannerConfig: {
        conversational: { agenticMode: true },
        requestedModel: moa,
      },
    },
  };
}

/**
 * 纯只读探测运行中客户端真实支持的模型列表（通过 GetCascadeModelConfigData，零创建会话副作用）。
 */
export async function probeClientLsAvailableModels({ force = false, fetchImpl = fetch, homeDir = os.homedir() } = {}) {
  const endpoint = await discoverClientLanguageServer({ force, fetchImpl, homeDir });
  if (!endpoint) return [];
  const { models } = await fetchClientCascadeModelCatalog(endpoint, { force, fetchImpl });
  return models.map(({ id, name }) => ({ id, name }));
}

/**
 * 自动发现本机正在运行的 Google Antigravity 客户端 Language Server 端点。
 */
export async function discoverClientLanguageServer({ force = false, fetchImpl = fetch, homeDir = os.homedir() } = {}) {
  const now = Date.now();
  if (!force && cachedEndpoint && cachedHomeDir === homeDir && (now - cachedAt) < ENDPOINT_TTL_MS) {
    return cachedEndpoint;
  }

  const candidates = [];
  const seenAddresses = new Set();

  // 1. 扫描客户端守护目录 ~/.gemini/{antigravity,antigravity-ide}/daemon/*.json
  for (const prod of DAEMON_PRODUCT_DIRS) {
    const daemonDir = path.join(homeDir, '.gemini', prod, 'daemon');
    let files = [];
    try {
      if (fs.existsSync(daemonDir)) {
        files = fs.readdirSync(daemonDir)
          .filter((f) => /\.json$/i.test(f))
          .map((f) => {
            const full = path.join(daemonDir, f);
            let mtime = 0;
            try { mtime = fs.statSync(full).mtimeMs; } catch {}
            const isHub = /^hub_/i.test(f) ? 1 : 0;
            return { full, mtime, prod, isHub };
          })
          .sort((a, b) => (b.isHub !== a.isHub ? b.isHub - a.isHub : b.mtime - a.mtime));
      }
    } catch {}

    for (const item of files.slice(0, 18)) {
      try {
        const raw = JSON.parse(fs.readFileSync(item.full, 'utf8'));
        const port = Number(raw?.httpPort);
        const csrfToken = String(raw?.csrfToken || '').trim();
        if (!Number.isInteger(port) || port <= 0 || !csrfToken) continue;
        if (raw?.pid && !isPidAlive(raw.pid)) continue;
        const address = `127.0.0.1:${port}`;
        if (seenAddresses.has(address)) continue;
        seenAddresses.add(address);
        candidates.push({
          address,
          csrfToken,
          pid: Number(raw.pid) || null,
          lsVersion: String(raw.lsVersion || ''),
          product: item.prod,
          source: 'daemon-hub',
        });
      } catch {}
    }
  }

  // 2. 回退读取 Sidecar 宿主注入的环境变量
  if (process.env.ANTIGRAVITY_LS_ADDRESS && process.env.ANTIGRAVITY_CSRF_TOKEN) {
    const envAddr = String(process.env.ANTIGRAVITY_LS_ADDRESS).trim();
    if (!seenAddresses.has(envAddr)) {
      seenAddresses.add(envAddr);
      candidates.push({
        address: envAddr,
        csrfToken: String(process.env.ANTIGRAVITY_CSRF_TOKEN).trim(),
        pid: null,
        lsVersion: '',
        product: 'antigravity',
        source: 'sidecar-env',
      });
    }
  }

  const verified = [];
  for (const cand of candidates) {
    try {
      const wsInfo = await callClientLsRpc(
        cand,
        'exa.language_server_pb.LanguageServerService/GetWorkspaceInfos',
        {},
        2000,
        fetchImpl
      );
      if (!isValidWorkspaceInfosPayload(wsInfo)) continue;
      verified.push(cand);
      // 若单个最新候选已通过校验且总数仅 1 个，无需继续探测老文件
      if (candidates.length === 1) break;
    } catch {
      // 继续尝试下一个候选端口
    }
  }

  // 若存在多个存活 LS（例如同时开启了 IDE 窗口与 2.0 主应用），优先选择完整支持 ConversationService 的最新 Hub 端点
  if (verified.length > 1) {
    for (const cand of verified) {
      try {
        const listRes = await callClientLsRpc(
          cand,
          'product.v1.ConversationService/ListConversations',
          { pageSize: 1 },
          1500,
          fetchImpl
        );
        if (listRes && typeof listRes === 'object' && Array.isArray(listRes.conversations)) {
          cachedEndpoint = cand;
          cachedHomeDir = homeDir;
          cachedAt = Date.now();
          return cand;
        }
      } catch {}
    }
  }

  if (verified.length > 0) {
    cachedEndpoint = verified[0];
    cachedHomeDir = homeDir;
    cachedAt = Date.now();
    return verified[0];
  }

  cachedEndpoint = null;
  return null;
}

/**
 * 将猫猫会话 ID 登记到 state/client-ls-registry.json，供插件级 PreToolUse 钩子毫秒级识别。
 */
export function registerCatClientConversation(stateDir, conversationId) {
  const cid = String(conversationId || '').trim();
  if (!stateDir || !cid) return;
  const regFile = path.join(stateDir, 'client-ls-registry.json');
  let list = [];
  try {
    if (fs.existsSync(regFile)) {
      const parsed = JSON.parse(fs.readFileSync(regFile, 'utf8'));
      if (Array.isArray(parsed?.conversationIds)) list = parsed.conversationIds;
    }
  } catch {}
  if (!list.includes(cid)) {
    list.push(cid);
    if (list.length > 500) list = list.slice(-500);
    fs.mkdirSync(stateDir, { recursive: true });
    const tmp = `${regFile}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, `${JSON.stringify({ updatedAt: Date.now(), conversationIds: list }, null, 2)}\n`, 'utf8');
    fs.renameSync(tmp, regFile);
  }
}

function resolveTranscriptFile(conversationId, homeDir = os.homedir()) {
  for (const prod of DAEMON_PRODUCT_DIRS) {
    const full = path.join(homeDir, '.gemini', prod, 'brain', conversationId, '.system_generated', 'logs', 'transcript_full.jsonl');
    if (fs.existsSync(full)) return full;
    const compact = path.join(homeDir, '.gemini', prod, 'brain', conversationId, '.system_generated', 'logs', 'transcript.jsonl');
    if (fs.existsSync(compact)) return compact;
  }
  return path.join(homeDir, '.gemini', 'antigravity', 'brain', conversationId, '.system_generated', 'logs', 'transcript_full.jsonl');
}

function readBytes(fd, start, length) {
  const buffer = Buffer.allocUnsafe(length);
  let read = 0;
  while (read < length) {
    const count = fs.readSync(fd, buffer, read, length - read, start + read);
    if (!count) break;
    read += count;
  }
  return buffer.subarray(0, read);
}

function parseTranscriptLine(bytes) {
  try {
    const entry = JSON.parse(bytes.toString('utf8'));
    return entry && typeof entry === 'object' && !Array.isArray(entry) ? entry : null;
  } catch {
    return null;
  }
}

function createTranscriptReader(conversationId, homeDir) {
  let cursor = null;
  return () => {
    let fd;
    try {
      const file = resolveTranscriptFile(conversationId, homeDir);
      fd = fs.openSync(file, 'r');
      const stat = fs.fstatSync(fd);
      if (!stat.isFile()) return { entries: [], reset: false };
      const sameFile = cursor && cursor.file === file && cursor.dev === stat.dev && cursor.ino === stat.ino;
      if (sameFile && stat.size === cursor.offset && stat.mtimeMs === cursor.mtimeMs && stat.ctimeMs === cursor.ctimeMs) {
        return { entries: [], reset: false };
      }

      // Appends preserve both ends of the previous snapshot. Replace, truncate and
      // in-place rewrite invalidate the cursor and rescan once.
      const append = sameFile && stat.size > cursor.offset
        && readBytes(fd, 0, cursor.head.length).equals(cursor.head)
        && readBytes(fd, cursor.offset - cursor.tail.length, cursor.tail.length).equals(cursor.tail);
      const start = append ? cursor.offset : 0;
      const bytes = readBytes(fd, start, stat.size - start);
      const offset = start + bytes.length;
      const prefix = append ? cursor.partial : Buffer.alloc(0);
      const data = prefix.length ? Buffer.concat([prefix, bytes]) : bytes;
      const entries = [];
      let lineStart = 0;
      let skipParsedEof = append && cursor.parsedEof;
      for (let end = data.indexOf(10); end >= 0; end = data.indexOf(10, lineStart)) {
        const entry = parseTranscriptLine(data.subarray(lineStart, end));
        if (entry && !skipParsedEof) entries.push(entry);
        skipParsedEof = false;
        lineStart = end + 1;
      }
      const partial = data.subarray(lineStart);
      const last = partial.length ? parseTranscriptLine(partial) : null;
      if (last && !skipParsedEof) entries.push(last);
      cursor = {
        file,
        dev: stat.dev,
        ino: stat.ino,
        mtimeMs: stat.mtimeMs,
        ctimeMs: stat.ctimeMs,
        offset,
        head: readBytes(fd, 0, Math.min(128, offset)),
        tail: readBytes(fd, Math.max(0, offset - 128), Math.min(128, offset)),
        partial: Buffer.from(partial),
        parsedEof: Boolean(last),
      };
      return { entries, reset: !append };
    } catch {
      return { entries: [], reset: false };
    } finally {
      if (fd !== undefined) fs.closeSync(fd);
    }
  };
}

/**
 * 将 GetCascadeTrajectory 内存步骤转换为与 transcript_full.jsonl 一致的统一条目结构，
 * 供未生成磁盘 transcript 日志的客户端版本（如 StartCascade 模式或经典版 IDE）无缝解析。
 */
function convertTrajectoryStepsToEntries(steps) {
  if (!Array.isArray(steps)) return [];
  const entries = [];
  for (let idx = 0; idx < steps.length; idx += 1) {
    const step = steps[idx];
    if (!step || typeof step !== 'object') continue;
    const rawType = String(step.type || '');
    if (rawType === 'CORTEX_STEP_TYPE_PLANNER_RESPONSE') {
      const stepStatus = String(step.status || '').toUpperCase();
      if (stepStatus && (stepStatus.includes('RUNNING') || stepStatus.includes('GENERATING'))) {
        continue;
      }
      const pr = step.plannerResponse || {};
      const meta = step.metadata || {};
      const mu = meta.modelUsage || {};
      const rawCalls = Array.isArray(pr.toolCalls) ? pr.toolCalls : [];
      const toolCalls = rawCalls.map((tc) => {
        let parsedArgs = {};
        if (tc?.argumentsJson && typeof tc.argumentsJson === 'string') {
          try { parsedArgs = JSON.parse(tc.argumentsJson); } catch {}
        } else if (tc?.args && typeof tc.args === 'object') {
          parsedArgs = tc.args;
        }
        return {
          id: String(tc?.id || ''),
          name: String(tc?.name || tc?.toolName || ''),
          args: parsedArgs,
        };
      });
      entries.push({
        type: 'PLANNER_RESPONSE',
        step_index: idx,
        model: String(meta.generatorModel || mu.model || ''),
        thinking: typeof pr.thinking === 'string' ? pr.thinking : '',
        content: typeof pr.modifiedResponse === 'string' && pr.modifiedResponse
          ? pr.modifiedResponse
          : (typeof pr.response === 'string' ? pr.response : ''),
        tool_calls: toolCalls,
        usage: mu,
      });
    } else if (rawType === 'CORTEX_STEP_TYPE_ERROR_MESSAGE') {
      const errObj = step.errorMessage?.error || step.errorMessage || step.error || {};
      const msg = formatCascadeErrorMessage(errObj);
      entries.push({
        type: 'ERROR_MESSAGE',
        step_index: idx,
        error: msg,
      });
    } else if (
      rawType === 'CORTEX_STEP_TYPE_MCP_TOOL'
      || rawType === 'CORTEX_STEP_TYPE_GENERIC'
      || rawType === 'CORTEX_STEP_TYPE_RUN_COMMAND'
      || rawType === 'CORTEX_STEP_TYPE_VIEW_FILE'
      || rawType === 'CORTEX_STEP_TYPE_CODE_ACTION'
    ) {
      const status = String(step.status || '').toUpperCase();
      if (!/(?:DONE|COMPLETED|SUCCEEDED|ERROR|FAILED|CANCELLED|CANCELED)/.test(status)) continue;
      const isErr = /ERROR|FAILED|CANCELLED|CANCELED/.test(status);
      const result = step.mcpTool?.result ?? step.mcpTool?.output ?? step.generic?.result ?? step.content;
      entries.push({
        type: 'GENERIC',
        step_index: idx,
        status: isErr ? 'ERROR' : 'DONE',
        content: typeof result === 'string' ? result : (result == null ? '' : JSON.stringify(result)),
      });
    }
  }
  return entries;
}

export function formatCascadeErrorMessage(errInput) {
  if (!errInput) return '';
  if (typeof errInput === 'string') return errInput.trim();
  const errObj = errInput?.error && typeof errInput.error === 'object' ? errInput.error : errInput;
  const userMsg = String(errObj?.userErrorMessage || '').trim();
  const detailMsg = String(
    errObj?.shortError
    || errObj?.modelErrorMessage
    || errObj?.message
    || (typeof errObj?.fullError === 'string' ? errObj.fullError.split('\n')[0] : '')
    || ''
  ).trim();
  const codeSuffix = errObj?.errorCode !== undefined && errObj?.errorCode !== null && errObj?.errorCode !== 0
    ? ` [code=${errObj.errorCode}]`
    : '';
  if (detailMsg && userMsg && detailMsg !== userMsg && !userMsg.includes(detailMsg)) {
    return `${userMsg} (${detailMsg})${codeSuffix}`;
  }
  return `${detailMsg || userMsg}${codeSuffix}`.trim();
}

function mapCascadeRunStatus(cascadeStatus) {
  const s = String(cascadeStatus || '').toUpperCase();
  if (!s) return '';
  if (s.includes('RUNNING') || s.includes('QUEUED') || s.includes('STARTING')) return 'RUN_STATE_RUNNING';
  if (s.includes('IDLE') || s.includes('DONE') || s.includes('COMPLETED') || s.includes('CANCEL') || s.includes('ERROR')) {
    return 'RUN_STATE_IDLE';
  }
  return '';
}

/**
 * 判断轨迹当前是否正处于「等待用户在客户端点击权限审批 / 确认」的阻塞态。
 */
export function detectCascadeWaitingApproval(trajRes) {
  const topStatus = String(trajRes?.status || trajRes?.trajectory?.status || '').toUpperCase();
  if (topStatus.includes('WAITING_FOR_USER') || topStatus.includes('WAITING_FOR_APPROVAL')) {
    return true;
  }
  const steps = Array.isArray(trajRes?.trajectory?.steps) ? trajRes.trajectory.steps : [];
  for (let i = Math.max(0, steps.length - 5); i < steps.length; i += 1) {
    const step = steps[i];
    if (!step || step.type === 'CORTEX_STEP_TYPE_USER_INPUT') continue;
    const st = String(step.status || '').toUpperCase();
    if (st.includes('WAITING') || st.includes('PENDING_APPROVAL') || st.includes('REQUIRES_APPROVAL')) {
      return true;
    }
  }
  return false;
}

let cachedOnebotMcp = {
  address: '',
  serverName: 'agy-hakimipara_onebot',
  ready: false,
  checkedAt: 0,
};

const ONEBOT_MCP_CHECK_TTL_MS = 3 * 60 * 1000;

/**
 * 探测并确保客户端 Language Server 上的 OneBot MCP 服务已就绪。
 * 解决初次安装/配置插件后客户端尚未刷新 MCP 列表，导致群聊会话中 call_mcp_tool 无法执行的问题。
 */
export async function ensureOnebotMcpReady(endpoint, { fetchImpl = fetch, log = () => {}, forceRefresh = false } = {}) {
  const defaultName = 'agy-hakimipara_onebot';
  if (!endpoint?.address) {
    return { serverName: defaultName, ready: false, refreshed: false };
  }
  const now = Date.now();
  if (
    !forceRefresh
    && cachedOnebotMcp.address === endpoint.address
    && cachedOnebotMcp.ready
    && (now - cachedOnebotMcp.checkedAt) < ONEBOT_MCP_CHECK_TTL_MS
  ) {
    return { serverName: cachedOnebotMcp.serverName, ready: true, refreshed: false };
  }

  let serverName = cachedOnebotMcp.address === endpoint.address ? cachedOnebotMcp.serverName : defaultName;
  let ready = false;
  let refreshed = false;

  try {
    const res = await callClientLsRpc(
      endpoint,
      'exa.language_server_pb.LanguageServerService/GetMcpServerStates',
      {},
      4000,
      fetchImpl
    );
    const states = Array.isArray(res?.states) ? res.states : [];
    const match = states.find((s) => {
      const orig = String(s?.spec?.originalServerName || '').trim().toLowerCase();
      const name = String(s?.spec?.serverName || '').trim();
      return orig === 'onebot' || /(?:^|[_:/-])onebot$/i.test(name);
    });
    if (match?.spec?.serverName) {
      serverName = String(match.spec.serverName).trim();
    }
    const status = String(match?.status || '');
    const toolCount = Array.isArray(match?.tools) ? match.tools.length : 0;
    ready = Boolean(match) && status === 'MCP_SERVER_STATUS_READY' && toolCount > 0;

    if (!ready || forceRefresh) {
      log(`[client-ls] 检测到 OneBot MCP (${serverName}) ${forceRefresh ? '需要刷新' : `未就绪 (${status || 'missing'}, tools=${toolCount})`}，正在自动刷新客户端 MCP…`);
      try {
        await callClientLsRpc(
          endpoint,
          'exa.language_server_pb.LanguageServerService/RefreshMcpServers',
          { serverName },
          6000,
          fetchImpl
        );
        refreshed = true;
      } catch (refErr) {
        log(`[client-ls] 自动刷新 MCP (${serverName}) 失败: ${refErr?.message ?? refErr}`);
      }
    }
  } catch {
    // 兼容旧版或不支持 GetMcpServerStates 的测试/客户端环境，静默回退默认服务名
  }

  cachedOnebotMcp = {
    address: endpoint.address,
    serverName,
    ready: ready || refreshed,
    checkedAt: Date.now(),
  };
  return { serverName, ready: ready || refreshed, refreshed };
}

// [local-custom-envelope]
export function buildFirstTurnSystemEnvelope(_workspaceDir, userPrompt, {
  onebotServerName = 'agy-hakimipara_onebot',
  homeDir = os.homedir(),
} = {}) {
  const safeServer = String(onebotServerName || 'agy-hakimipara_onebot').trim() || 'agy-hakimipara_onebot';
  let customAgents = '';
  try {
    const p = path.join(homeDir, '.gemini', 'agy-hakimipara', 'custom-agents.md');
    if (fs.existsSync(p)) customAgents = fs.readFileSync(p, 'utf8').trim();
  } catch {}
  const toolQuickRef = isQqPrompt(userPrompt) ? [
    `【MCP ServerName="${safeServer}"】`,
    '以下均带 key、token。发言 qq_send_message(messages,throughSeq)；潜水 qq_mark_read(throughSeq)。',
    '看图 qq_get_message_images(messageId)；转发 qq_get_forward_msg(id)；补拉 qq_get_unread_messages(afterSeq,limit)。',
  ].join('\n') : '';
  return [
    SANDBOX_PROMPT_MARKER,
    customAgents,
    toolQuickRef,
    userPrompt,
  ].filter(Boolean).join('\n\n');
}

function isQqPrompt(text) {
  return /【会话令牌】|qq_mark_read|qq_send_message/.test(String(text ?? ''));
}

function resolveToolCallName(rawName, args) {
  return rawName === 'call_mcp_tool'
    ? String(args.ToolName || args.toolName || args.tool_name || '')
    : rawName;
}

function isImageSubagentCall(name, params) {
  return /(?:^|_)(?:invoke_subagent|run_subagent)$/.test(name)
    && [params.TypeName, params.typeName, params.type_name, params.agent, params.agentName,
      params.AgentName, params.agentType, params.subagent_type].some((value) => String(value ?? '').trim() === 'image-generator');
}

// Give a confirmed long-running tool its own budget, without inflating chat turns.
export function agyToolWaitMs(rawName, args = {}, imageToolTimeoutMs = 180_000) {
  const name = resolveToolCallName(rawName, args);
  const params = args.Arguments || args.arguments || args;
  if (/(?:^|_)qq_codex_generate_image$|^generate_image$/.test(name)
    || isImageSubagentCall(name, params)) {
    return Math.max(0, Number(imageToolTimeoutMs) || 0);
  }
  if (/(?:^|_)qq_wait_for_messages$/.test(name)) {
    const requested = Number(params.timeoutMs);
    if (Number.isFinite(requested) && requested > 0) return Math.min(requested, 600_000) + 15_000;
  }
  return 0;
}

export function buildFollowUpEnvelope(userPrompt, { onebotServerName = 'agy-hakimipara_onebot' } = {}) {
  const text = String(userPrompt ?? '');
  if (!isQqPrompt(text)) {
    return `${SANDBOX_PROMPT_MARKER}\n${text}`;
  }
  const safeServer = String(onebotServerName || 'agy-hakimipara_onebot').trim() || 'agy-hakimipara_onebot';
  return `${SANDBOX_PROMPT_MARKER}\n【MCP ServerName="${safeServer}"】\n\n${text}`;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function submitUncertain(cause) {
  const error = new Error('客户端提交结果不明，未确认会话收到本轮消息', { cause });
  error.submitUncertain = true;
  return error;
}

function isAmbiguousSubmission(error) {
  const status = Number(error?.status);
  return !status || status === 408 || status === 409 || status >= 500;
}

function isUnavailableRpc(error) {
  return [404, 405, 501].includes(error?.status) || /^(?:unimplemented|not_implemented)$/i.test(error?.code);
}

function isRejectedModel(error) {
  return [400, 404, 422].includes(error?.status)
    && /unknown model|invalid model|model .*not (?:found|available|supported)|available models:/i.test(String(error?.message || ''));
}

async function reconcileCreatedConversation(endpoint, submitTag, fetchImpl) {
  for (const delay of [0, 150, 450]) {
    if (delay) await sleep(delay);
    try {
      const result = await callClientLsRpc(
        endpoint,
        'product.v1.ConversationService/ListConversations',
        { pageSize: 50 },
        3500,
        fetchImpl
      );
      for (const item of result?.conversations || []) {
        const conversation = item?.conversation || item;
        const tags = conversation?.annotations?.tags || conversation?.tags;
        const id = extractConversationId(conversation);
        if (id && Array.isArray(tags) && tags.includes(submitTag)) return id;
      }
    } catch {}
  }
  return '';
}

function transcriptStepIndex(entry) {
  const value = entry?.step_index ?? entry?.stepIndex;
  return value != null && Number.isInteger(Number(value)) && Number(value) >= 0 ? Number(value) : null;
}

function isMatchingUserInput(entry, text) {
  if (!['USER_INPUT', 'CORTEX_STEP_TYPE_USER_INPUT'].includes(entry?.type)) return false;
  if (entry.content === text || entry.text === text) return true;
  const input = entry.userInput || entry.user_input || entry.content || entry;
  const items = input?.items || input?.message?.items;
  return Array.isArray(items) && items.some((item) => item?.text === text);
}

async function sendCascadeTurn(endpoint, { convId, text, cascadeConfig, diskCount = 0, minStepIdx = 0 }, { fetchImpl, homeDir, log }) {
  try {
    await callClientLsRpc(
      endpoint,
      'exa.language_server_pb.LanguageServerService/SendUserCascadeMessage',
      {
        cascadeId: convId,
        items: [{ text }],
        ...(cascadeConfig ? { cascadeConfig } : {}),
      },
      20_000,
      fetchImpl
    );
  } catch (error) {
    if (!isAmbiguousSubmission(error) || isUnavailableRpc(error) || isRejectedModel(error)) throw error;
    const readTranscript = createTranscriptReader(convId, homeDir);
    let ordinal = 0;
    for (const delay of [0, 150, 450]) {
      if (delay) await sleep(delay);
      const { entries, reset } = readTranscript();
      if (reset) ordinal = 0;
      const acceptedInTranscript = entries.some((entry, index) => {
        const step = transcriptStepIndex(entry);
        return (step == null ? ordinal + index >= diskCount : step >= minStepIdx) && isMatchingUserInput(entry, text);
      });
      ordinal += entries.length;
      let acceptedInTrajectory = false;
      if (!acceptedInTranscript) {
        try {
          const result = await callClientLsRpc(
            endpoint,
            'exa.language_server_pb.LanguageServerService/GetCascadeTrajectory',
            { cascadeId: convId },
            3500,
            fetchImpl
          );
          const steps = result?.trajectory?.steps;
          acceptedInTrajectory = Array.isArray(steps) && steps.slice(minStepIdx).some((step) => isMatchingUserInput(step, text));
        } catch {}
      }
      if (acceptedInTranscript || acceptedInTrajectory) {
        log(`[client-ls] 核对到会话 ${convId} 已接收提交，继续监测本轮`);
        return;
      }
    }
    throw submitUncertain(error);
  }
}

/** Create with the hub protocol, then use StartCascade only after a definite rejection. */
async function createClientConversationWithFallback({
  endpoint,
  title,
  requestedModel,
  modelExplicit,
  firstTurnText,
  stateDir,
  fetchImpl,
  homeDir,
  log = () => {},
}) {
  const requested = String(requestedModel || '').trim();
  const { models } = await fetchClientCascadeModelCatalog(endpoint, { fetchImpl });
  const knownModels = models.map((model) => model.id);
  let targetModel = modelExplicit
    ? (knownModels.find((id) => id.toLowerCase() === requested.toLowerCase()) || requested)
    : resolveCompatibleClientLsModel(requested, knownModels);
  const submitTag = `qq-submit-${randomUUID()}`;
  let rejection;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    let response;
    try {
      response = await callClientLsRpc(
        endpoint,
        'product.v1.ConversationService/CreateConversation',
        { title, ...(targetModel ? { model: targetModel } : {}), tags: ['qq-cat', submitTag], prompt: [{ text: firstTurnText }] },
        25_000,
        fetchImpl
      );
    } catch (error) {
      if (isUnavailableRpc(error)) {
        rejection = error;
        break;
      }
      if (isRejectedModel(error)) {
        rejection = error;
        if (modelExplicit || attempt > 0) break;
        const listed = parseAvailableModelsFromError(error.message);
        const candidate = resolveCompatibleClientLsModel(requestedModel, listed.length ? listed : knownModels);
        targetModel = candidate !== targetModel ? candidate : '';
        continue;
      }
      if (!isAmbiguousSubmission(error)) throw error;
      rejection = error;
    }

    const id = extractConversationId(response) || await reconcileCreatedConversation(endpoint, submitTag, fetchImpl);
    if (id) return { convId: id, effectiveModel: targetModel || 'default' };
    throw submitUncertain(rejection);
  }

  const resolved = await buildCascadeConfigForModel(endpoint, requestedModel, { modelExplicit, fetchImpl });
  if (modelExplicit && !resolved) {
    throw new Error(`客户端底层协议没有指定模型 ${requestedModel} 的映射`, { cause: rejection });
  }
  log(`[client-ls] CreateConversation 拒绝请求，切换 StartCascade 协议（model=${resolved?.resolvedModelId || targetModel || 'default'}）`);

  const diagnostics = [];
  for (const source of ['CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT', 'CORTEX_TRAJECTORY_SOURCE_IDE']) {
    let id;
    try {
      const started = await callClientLsRpc(
        endpoint,
        'exa.language_server_pb.LanguageServerService/StartCascade',
        { source },
        15_000,
        fetchImpl
      );
      id = extractConversationId(started);
      if (!id) {
        diagnostics.push(`StartCascade(${source}) 无 cascadeId`);
        continue;
      }
    } catch (error) {
      diagnostics.push(`StartCascade(${source}) 失败: ${String(error?.message || error).slice(0, 140)}`);
      continue;
    }
    registerCatClientConversation(stateDir, id);
    await sendCascadeTurn(endpoint, { convId: id, text: firstTurnText, cascadeConfig: resolved?.cascadeConfig }, { fetchImpl, homeDir, log });
    return { convId: id, effectiveModel: resolved?.resolvedModelId || targetModel || 'default' };
  }

  throw new Error(`客户端内置引擎创建会话失败 (ls=${endpoint.address})：${diagnostics.join('；')}`, { cause: rejection });
}

/**
 * 在客户端内置 Language Server 上执行一轮猫猫对话。
 */
export async function executeClientLsTurn({
  workspaceDir,
  stateDir,
  conversationId: existingConvId,
  sessionKey = '',
  model = 'flash',
  modelExplicit = false,
  promptText = '',
  timeoutMs = 600_000,
  imageToolTimeoutMs = 180_000,
  turnState = {},
  onConversationId,
  onInit,
  onThinking,
  onToolCall,
  onToolResult,
  onAssistantStep,
  fetchImpl = fetch,
  homeDir = os.homedir(),
  pollIntervalMs = 130,
  approvalCheckIntervalMs = 2000,
  liveThinkingProbeIntervalMs = 550,
  maxThinkingMs = 75_000,
  maxThinkingChars = 5500,
  log = () => {},
}) {
  let endpoint = await discoverClientLanguageServer({ force: false, fetchImpl, homeDir });
  if (!endpoint) {
    endpoint = await discoverClientLanguageServer({ force: true, fetchImpl, homeDir });
  }
  if (!endpoint) {
    throw new Error('未检测到运行中的 Google Antigravity 客户端（请保持客户端窗口开启，或安装 agy CLI 切换为 CLI 模式）');
  }

  let convId = existingConvId ? String(existingConvId).trim() : '';
  let baselineCount = 0;
  let rawTrajBaselineLen = 0;
  let maxDiskStepIdx = -1;
  let readTranscript = null;
  let turnText = '';
  let effectiveModel = model || 'flash';
  let wasCreatedFresh = false;
  const convTitle = sessionKey ? `[QQ猫猫] ${sessionKey}` : '[QQ猫猫] 会话';
  let freshTitle = '';
  let pendingArchivePromise = null;
  let unarchivedForApproval = false;
  let lastApprovalProbeAt = 0;
  let followUpRunningReArchived = false;
  let midTurnReArchiveCount = 0;
  let lastMidTurnReArchiveAt = 0;

  // 若已有 conversationId，先读取当前 transcript 行数作为本轮增量起点，并直接沿用会话自身持久化模型续聊
  // （切勿在 CreateConversation 标准会话续聊时强行覆写 cascadeConfig，否则部分 MODEL_PLACEHOLDER_* 会在服务端触发 unknown model key）
  if (convId) {
    registerCatClientConversation(stateDir, convId);
    readTranscript = createTranscriptReader(convId, homeDir);
    const { entries: preDiskEntries } = readTranscript();
    baselineCount = preDiskEntries.length;
    maxDiskStepIdx = preDiskEntries.reduce((max, entry, i) => Math.max(max, transcriptStepIndex(entry) ?? i), -1);
    if (baselineCount === 0) {
      try {
        const preTraj = await callClientLsRpc(
          endpoint,
          'exa.language_server_pb.LanguageServerService/GetCascadeTrajectory',
          { cascadeId: convId },
          4000,
          fetchImpl
        );
        const preSteps = preTraj?.trajectory?.steps;
        rawTrajBaselineLen = Array.isArray(preSteps) ? preSteps.length : 0;
      } catch {}
    }
    try {
      const activeServerName = cachedOnebotMcp.address === endpoint.address && cachedOnebotMcp.serverName
        ? cachedOnebotMcp.serverName
        : 'agy-hakimipara_onebot';
      turnText = buildFollowUpEnvelope(promptText, { onebotServerName: activeServerName });
      await sendCascadeTurn(endpoint, {
        convId, text: turnText, diskCount: baselineCount, minStepIdx: Math.max(rawTrajBaselineLen, maxDiskStepIdx + 1),
      }, { fetchImpl, homeDir, log });
      // Antigravity 客户端收到 SendUserCascadeMessage 会自动把会话取消归档，
      // 必须立即重新压回 archived: true，防止从第 2 轮起每轮结束都弹出 Agent finished 系统通知。
      pendingArchivePromise = setClientConversationArchived(endpoint, convId, true, {
        title: convTitle,
        tags: ['qq-cat'],
        fetchImpl,
        log,
      });
    } catch (err) {
      // 如果旧会话已被删除或不存在，自动回退新建会话
      if (!err?.submitUncertain && !isRejectedModel(err) && (
        err?.status === 404 || /(?:cascade|conversation|trajectory).*(?:not[_\s-]?found|does not exist)/i.test(String(err?.message || ''))
      )) {
        convId = '';
        baselineCount = 0;
        rawTrajBaselineLen = 0;
        maxDiskStepIdx = -1;
      } else {
        throw err;
      }
    }
  }

  // 首次会话（或旧会话失效重建）
  if (!convId) {
    wasCreatedFresh = true;
    const mcpState = await ensureOnebotMcpReady(endpoint, { fetchImpl, log });
    freshTitle = sessionKey ? `[QQ猫猫] ${sessionKey}` : '[QQ猫猫] 会话';
    turnText = buildFirstTurnSystemEnvelope(workspaceDir, promptText, {
      onebotServerName: mcpState.serverName,
      homeDir,
    });
    const bootstrap = await createClientConversationWithFallback({
      endpoint,
      title: freshTitle,
      requestedModel: model,
      modelExplicit,
      firstTurnText: turnText,
      stateDir,
      fetchImpl,
      homeDir,
      log,
    });
    convId = bootstrap.convId;
    effectiveModel = bootstrap.effectiveModel;
    readTranscript = createTranscriptReader(convId, homeDir);

    registerCatClientConversation(stateDir, convId);
    onConversationId?.(convId);

    // 自动静默归档，不刷屏污染客户端左侧对话列表（ConversationService 不可用时自动降级 LanguageServerService）
    pendingArchivePromise = setClientConversationArchived(endpoint, convId, true, {
      title: freshTitle,
      tags: ['qq-cat'],
      fetchImpl,
      log,
    });
  } else {
    onConversationId?.(convId);
  }

  onInit?.({ conversationId: convId, model: effectiveModel });

  // 挂载取消钩子：当外部调用 stopSessionWork 时立即通知客户端停止该会话
  if (turnState) {
    turnState.cancelClientLs = async () => {
      try {
        await callClientLsRpc(
          endpoint,
          'exa.language_server_pb.LanguageServerService/CancelCascadeInvocation',
          { cascadeId: convId },
          5000,
          fetchImpl
        );
      } catch {}
    };
  }

  // 新步骤刷新聊天期限，只有已发出的长耗时工具可单独延长等待。
  const baseTimeoutMs = Math.max(1, Number(timeoutMs) || 600_000);
  const stepIdleTimeoutMs = baseTimeoutMs;
  const absoluteMaxDeadline = Date.now() + Math.max(stepIdleTimeoutMs, 45 * 60_000);
  let idleDeadline = Date.now() + stepIdleTimeoutMs;

  let diskOrdinal = baselineCount;
  let usingDiskTranscript = baselineCount > 0;
  const inFlightMinStepIdx = Math.max(rawTrajBaselineLen, maxDiskStepIdx + 1);
  const consumedEntries = new Set();
  const streamedThinkingByStep = new Map();
  const thinkingStartByStep = new Map();
  const completedStepThinkingFlushed = new Set();
  const effMaxThinkingMs = Number.isFinite(Number(maxThinkingMs)) && Number(maxThinkingMs) > 0
    ? Number(maxThinkingMs)
    : 0;
  const effMaxThinkingChars = Number.isFinite(Number(maxThinkingChars)) && Number(maxThinkingChars) > 0
    ? Math.round(Number(maxThinkingChars))
    : 0;
  let thinkingGuardReason = '';
  let thinkingGuardMeta = null;
  const pendingToolBatch = [];
  let sawRunningOrNewStep = false;
  let idlePollsAfterNewUserInput = 0;
  let finalResponseText = '';
  let lastSystemError = '';
  let lastErrorIsTool = false;
  let lastOutcomeStep = -1;
  let sawPlannerSuccess = false;
  let sawPlannerThisAttempt = false;
  let totalInputTokens = 0;
  let totalCacheReadTokens = 0;
  let totalOutputTokens = 0;
  let totalCacheWriteTokens = 0;
  let totalThinkingTokens = 0;
  let lastStepPromptTokens = 0;
  let actualModel = effectiveModel;
  let imageCallbackDeadline = 0;
  let waitingForImageCallback = false;
  const imageCallbackWaitMs = Math.min(120_000, Math.max(0, Number(imageToolTimeoutMs) || 0));

  const tripThinkingGuard = (stepIdx, chars, startedAt) => {
    if (thinkingGuardReason) return;
    const elapsedSec = Number((Math.max(0, Date.now() - (startedAt || Date.now())) / 1000).toFixed(1));
    thinkingGuardReason = `单步思考超过防卡死上限（step=${stepIdx}, ${chars} 字 / ${elapsedSec}s），已自动中止思考避免卡死`;
    thinkingGuardMeta = { stepIdx, thinkingChars: chars, thinkingSeconds: elapsedSec };
    log(`[client-ls] 🛡️ ${thinkingGuardReason}`);
  };

  const checkThinkingDurationOnly = () => {
    if (!effMaxThinkingMs || thinkingGuardReason) return;
    const nowTs = Date.now();
    for (const [stepIdx, startedAt] of thinkingStartByStep.entries()) {
      if (completedStepThinkingFlushed.has(stepIdx)) continue;
      if ((nowTs - startedAt) >= effMaxThinkingMs) {
        const chars = (streamedThinkingByStep.get(stepIdx) || '').length;
        tripThinkingGuard(stepIdx, chars, startedAt);
        return;
      }
    }
  };

  const streamInFlightThinkingFromTrajectory = (trajSteps) => {
    if (!Array.isArray(trajSteps) || trajSteps.length === 0) return;
    for (let idx = inFlightMinStepIdx; idx < trajSteps.length; idx += 1) {
      if (completedStepThinkingFlushed.has(idx)) continue;
      const step = trajSteps[idx];
      if (!step || step.type !== 'CORTEX_STEP_TYPE_PLANNER_RESPONSE') continue;
      const liveThinking = typeof step?.plannerResponse?.thinking === 'string'
        ? step.plannerResponse.thinking
        : '';
      if (!liveThinking) continue;
      if (!thinkingStartByStep.has(idx)) {
        thinkingStartByStep.set(idx, Date.now());
      }
      const prev = streamedThinkingByStep.get(idx) || '';
      if (!prev) {
        if (!liveThinking.trim()) continue;
        streamedThinkingByStep.set(idx, liveThinking);
        onThinking?.(liveThinking, idx);
        sawRunningOrNewStep = true;
      } else if (liveThinking.length > prev.length && liveThinking.startsWith(prev)) {
        const delta = liveThinking.slice(prev.length);
        streamedThinkingByStep.set(idx, liveThinking);
        onThinking?.(delta, idx);
        sawRunningOrNewStep = true;
      }

      // 仅对仍在思考、尚未结束的步骤做时长/字数硬熔断，防止纯思考无限续命看门狗
      const stepStatus = String(step.status || '').toUpperCase();
      const stillThinking = !stepStatus || stepStatus.includes('RUNNING') || stepStatus.includes('GENERATING');
      if (stillThinking) {
        const startedAt = thinkingStartByStep.get(idx) || Date.now();
        if (
          (effMaxThinkingChars > 0 && liveThinking.length >= effMaxThinkingChars)
          || (effMaxThinkingMs > 0 && (Date.now() - startedAt) >= effMaxThinkingMs)
        ) {
          tripThinkingGuard(idx, liveThinking.length, startedAt);
          return;
        }
      }
    }
  };

  const processEntryList = (entries, startIdx) => {
    let progressed = false;
    for (let i = 0; i < entries.length; i += 1) {
      const entry = entries[i];
      const ordinal = startIdx + i;
      const indexedStep = transcriptStepIndex(entry);
      const stepNo = indexedStep ?? ordinal;
      if (indexedStep != null ? indexedStep < inFlightMinStepIdx : ordinal < baselineCount) continue;
      const type = String(entry?.type || '');
      const identity = `${stepNo}:${type}`;
      if (consumedEntries.has(identity)) continue;
      consumedEntries.add(identity);
      progressed = true;
      sawRunningOrNewStep = true;
      idleDeadline = Math.min(absoluteMaxDeadline, Date.now() + stepIdleTimeoutMs);

      if (type === 'PLANNER_RESPONSE') {
        sawPlannerSuccess = true;
        sawPlannerThisAttempt = true;
        lastSystemError = '';
        lastErrorIsTool = false;
        lastOutcomeStep = stepNo;
        if (entry.model) actualModel = String(entry.model);
        const fullThinking = typeof entry.thinking === 'string' ? entry.thinking : '';
        const prevStreamed = streamedThinkingByStep.get(stepNo) || '';
        if (prevStreamed) {
          if (fullThinking.length > prevStreamed.length && fullThinking.startsWith(prevStreamed)) {
            onThinking?.(fullThinking.slice(prevStreamed.length), stepNo);
          }
        } else if (fullThinking.trim()) {
          onThinking?.(fullThinking, stepNo);
        }
        if (fullThinking) streamedThinkingByStep.set(stepNo, fullThinking);
        completedStepThinkingFlushed.add(stepNo);
        const toolCalls = Array.isArray(entry.tool_calls) ? entry.tool_calls : [];
        for (let i = 0; i < toolCalls.length; i += 1) {
          const tc = toolCalls[i];
          if (!tc || typeof tc !== 'object') continue;
          const syntheticStep = stepNo * 100 + i + 1;
          const rawName = String(tc.name || '');
          const argsObj = tc.args && typeof tc.args === 'object' ? tc.args : {};
          const imageSubagent = isImageSubagentCall(rawName, argsObj);
          if (imageSubagent && imageCallbackWaitMs > 0) {
            imageCallbackDeadline = Date.now() + imageCallbackWaitMs;
          } else if (/(?:^|_)qq_(?:send_generated_image|codex_generate_image)$/.test(resolveToolCallName(rawName, argsObj))) {
            imageCallbackDeadline = 0;
          }
          onToolCall?.(syntheticStep, rawName, { name: rawName, parameters: argsObj });
          const toolBudget = agyToolWaitMs(rawName, argsObj, imageToolTimeoutMs);
          pendingToolBatch.push({ syntheticStep, rawName, imageSubagent, deadline: toolBudget > 0 ? Date.now() + toolBudget : 0 });
        }

        const usage = normalizeAgyUsage(entry.usage || entry, actualModel);
        const promptTokens = agyPromptTokens(usage);
        totalInputTokens += usage.inputTokens;
        totalCacheReadTokens += usage.cacheReadTokens;
        totalCacheWriteTokens += usage.cacheWriteTokens;
        totalOutputTokens += usage.outputTokens;
        totalThinkingTokens += usage.reasoningTokens;
        lastStepPromptTokens = promptTokens;

        const textContent = typeof entry.content === 'string' ? entry.content : '';
        if (textContent) {
          finalResponseText = textContent;
        }
        if (textContent || usage.total_tokens) {
          onAssistantStep?.({
            stepIndex: stepNo,
            text: textContent,
            model: actualModel,
            usage: usage.total_tokens ? usage : undefined,
          });
        }
      } else if (type === 'GENERIC') {
        const outputText = typeof entry?.content === 'string' ? entry.content : '';
        const isError = String(entry?.status || '').toUpperCase() === 'ERROR'
          || /Encountered error|permission_denied|blocked by hook|not found|无法执行/i.test(outputText);
        if (pendingToolBatch.length > 0) {
          const item = pendingToolBatch.shift();
          if (isError && item.imageSubagent) imageCallbackDeadline = 0;
          if (isError && item.rawName === 'call_mcp_tool' && !mcpRefreshTriggeredInTurn && shouldRefreshMcpOnToolError(outputText)) {
            mcpRefreshTriggeredInTurn = true;
            log(`[client-ls] 本轮 call_mcp_tool 触发 MCP 连接/服务异常（${outputText.slice(0, 120)}），已自动触发客户端 MCP 刷新自愈…`);
            void ensureOnebotMcpReady(endpoint, { fetchImpl, log, forceRefresh: true }).catch(() => {});
          }
          onToolResult?.(item.syntheticStep, item.rawName, {
            output: outputText,
            error: isError ? outputText.slice(0, 300) : undefined,
          }, isError);
        }
        if (isError && stepNo >= lastOutcomeStep) {
          lastSystemError = outputText || '客户端工具执行失败';
          lastErrorIsTool = true;
          lastOutcomeStep = stepNo;
        }
      } else if (type === 'ERROR_MESSAGE') {
        const errMsg = formatCascadeErrorMessage(entry?.error || entry?.content || entry);
        if (errMsg && stepNo >= lastOutcomeStep) {
          lastSystemError = errMsg;
          lastErrorIsTool = false;
          lastOutcomeStep = stepNo;
        }
      }
    }
    return progressed;
  };

  const consumeAvailableSteps = (fallbackTrajSteps = null) => {
    const { entries, reset } = readTranscript();
    if (reset) diskOrdinal = 0;
    let progressed = false;
    if (entries.length > 0) {
      usingDiskTranscript = true;
      progressed = processEntryList(entries, diskOrdinal);
      diskOrdinal += entries.length;
    }
    if (!usingDiskTranscript && Array.isArray(fallbackTrajSteps) && fallbackTrajSteps.length > 0) {
      progressed = processEntryList(convertTrajectoryStepsToEntries(fallbackTrajSteps), 0) || progressed;
    }
    return progressed;
  };

  let mcpRefreshTriggeredInTurn = false;

  const runPollLoop = async () => {
    let lastTrajSteps = null;
    while (!turnState?.aborted) {
      consumeAvailableSteps();
      const deadline = pendingToolBatch.reduce((latest, call) => Math.max(latest, call.deadline), idleDeadline);
      if (Date.now() > Math.min(deadline, absoluteMaxDeadline)) {
        if (turnState?.cancelClientLs) await turnState.cancelClientLs();
        const timeoutErr = new Error(deadline > idleDeadline
          ? '客户端工具执行等待超时'
          : `客户端会话回合无响应超时 (${Math.ceil(baseTimeoutMs / 1000)}s)`);
        timeoutErr.timedOut = true;
        throw timeoutErr;
      }

      let runState = '';
      let latestTrajSteps = null;
      let waitingApproval = false;
      let convArchivedNow = null;
      try {
        const st = await callClientLsRpc(
          endpoint,
          'product.v1.ConversationService/GetConversation',
          { conversationId: convId },
          6000,
          fetchImpl
        );
        runState = String(st?.state?.runState || st?.conversation?.state?.runState || '');
        const rawArchived = st?.conversation?.annotations?.archived ?? st?.annotations?.archived;
        if (typeof rawArchived === 'boolean') convArchivedNow = rawArchived;
      } catch {
        // ConversationService 不可用或瞬态超时时，自动回退底层 GetCascadeTrajectory
      }

      const nowTs = Date.now();
      const trajProbeInterval = (runState === 'RUN_STATE_RUNNING' || !sawRunningOrNewStep)
        ? Math.min(Math.max(150, Number(liveThinkingProbeIntervalMs) || 550), approvalCheckIntervalMs)
        : approvalCheckIntervalMs;
      const shouldProbeTraj = !runState || !usingDiskTranscript || (nowTs - lastApprovalProbeAt >= trajProbeInterval);
      if (shouldProbeTraj) {
        lastApprovalProbeAt = nowTs;
        try {
          const trajRes = await callClientLsRpc(
            endpoint,
            'exa.language_server_pb.LanguageServerService/GetCascadeTrajectory',
            { cascadeId: convId },
            6000,
            fetchImpl
          );
          latestTrajSteps = trajRes?.trajectory?.steps || null;
          if (detectCascadeWaitingApproval(trajRes)) {
            waitingApproval = true;
            runState = 'RUN_STATE_RUNNING';
            if (!unarchivedForApproval) {
              unarchivedForApproval = true;
              if (pendingArchivePromise) {
                await pendingArchivePromise.catch(() => null);
              }
              log(`[client-ls] 会话 ${convId} (${convTitle}) 正在等待客户端 MCP 权限审批，已自动取消归档并浮现至左侧栏；点击 Allow 放行（或在设置 → Permissions → MCP 添加 agy-hakimipara_onebot/* Allow 规则）后会自动重新隐藏`);
              await setClientConversationArchived(endpoint, convId, false, {
                title: `[需授权] ${convTitle}`,
                tags: ['qq-cat', 'needs-approval'],
                fetchImpl,
                log,
              });
            }
          } else if (!runState) {
            runState = mapCascadeRunStatus(trajRes?.status || trajRes?.trajectory?.status);
          }
        } catch {}
      }

      if (latestTrajSteps) {
        lastTrajSteps = latestTrajSteps;
        streamInFlightThinkingFromTrajectory(latestTrajSteps);
        consumeAvailableSteps(latestTrajSteps);
      }
      if (!thinkingGuardReason && runState === 'RUN_STATE_RUNNING') {
        checkThinkingDurationOnly();
      }
      if (thinkingGuardReason) {
        if (turnState?.cancelClientLs) await turnState.cancelClientLs();
        const guardErr = new Error(thinkingGuardReason);
        guardErr.thinkingGuardTripped = true;
        guardErr.thinkingChars = thinkingGuardMeta?.thinkingChars || 0;
        guardErr.thinkingSeconds = thinkingGuardMeta?.thinkingSeconds || 0;
        throw guardErr;
      }

      if (runState === 'RUN_STATE_RUNNING' || waitingApproval) {
        sawRunningOrNewStep = true;
        idlePollsAfterNewUserInput = 0;
        if (waitingForImageCallback) {
          waitingForImageCallback = false;
          imageCallbackDeadline = 0;
        }
        if (!waitingApproval && !unarchivedForApproval) {
          if (!wasCreatedFresh && !followUpRunningReArchived) {
            followUpRunningReArchived = true;
            pendingArchivePromise = setClientConversationArchived(endpoint, convId, true, {
              title: freshTitle || convTitle,
              tags: ['qq-cat'],
              fetchImpl,
              log,
            });
          } else if (convArchivedNow === false && midTurnReArchiveCount < 3 && (Date.now() - lastMidTurnReArchiveAt >= 1500)) {
            midTurnReArchiveCount += 1;
            lastMidTurnReArchiveAt = Date.now();
            pendingArchivePromise = setClientConversationArchived(endpoint, convId, true, {
              title: freshTitle || convTitle,
              tags: ['qq-cat'],
              fetchImpl,
              log,
            });
          }
        }
      } else if (runState === 'RUN_STATE_IDLE') {
        if (sawRunningOrNewStep) {
          // 再读一次落盘末尾，确保最后一个 PLANNER_RESPONSE 完整写入
          await sleep(80);
          consumeAvailableSteps(latestTrajSteps);
          if (!lastSystemError && Date.now() < Math.min(imageCallbackDeadline, absoluteMaxDeadline)) {
            if (!waitingForImageCallback) {
              log('[client-ls] 生图子任务已派发，继续监听客户端回调');
              waitingForImageCallback = true;
            }
            idleDeadline = Math.max(idleDeadline, imageCallbackDeadline);
            await sleep(pollIntervalMs);
            continue;
          }
          break;
        }
        idlePollsAfterNewUserInput += 1;
        const progressed = consumeAvailableSteps(latestTrajSteps);
        if (progressed || idlePollsAfterNewUserInput >= 6) {
          break;
        }
      }

      await sleep(pollIntervalMs);
    }

    // The final failure can exist only in memory, including after a planner called tools.
    if (!turnState?.aborted) {
      try {
        const checkTraj = await callClientLsRpc(
          endpoint,
          'exa.language_server_pb.LanguageServerService/GetCascadeTrajectory',
          { cascadeId: convId },
          5000,
          fetchImpl
        );
        if (Array.isArray(checkTraj?.trajectory?.steps)) lastTrajSteps = checkTraj.trajectory.steps;
      } catch {}
      consumeAvailableSteps(lastTrajSteps);
      const converted = convertTrajectoryStepsToEntries(lastTrajSteps);
      if (!sawPlannerThisAttempt || lastSystemError) {
        processEntryList(converted.filter((entry) => entry.step_index >= lastOutcomeStep), 0);
      } else {
        processEntryList(converted.filter((entry) => entry.type === 'ERROR_MESSAGE' && entry.step_index > lastOutcomeStep), 0);
      }
      rawTrajBaselineLen = lastTrajSteps?.length || rawTrajBaselineLen;
    }
  };

  await runPollLoop();

  // 确认执行器在规划前拒绝后，可补齐旧会话的模型配置。
  if (
    !turnState?.aborted
    && !sawPlannerSuccess
    && (!modelExplicit || !wasCreatedFresh)
    && /plan model not specified|unknown model key/i.test(lastSystemError)
  ) {
    const retryCfg = await buildCascadeConfigForModel(endpoint, model, { modelExplicit, preferDefault: !modelExplicit, fetchImpl });
    if (retryCfg?.cascadeConfig) {
      log(`[client-ls] 模型执行器在规划前拒绝请求，补齐模型配置 (${retryCfg.resolvedModelId}) 后重试`);
      lastSystemError = '';
      lastErrorIsTool = false;
      sawRunningOrNewStep = false;
      sawPlannerThisAttempt = false;
      idlePollsAfterNewUserInput = 0;
      idleDeadline = Math.min(absoluteMaxDeadline, Date.now() + stepIdleTimeoutMs);
      await sendCascadeTurn(endpoint, {
        convId,
        text: turnText,
        cascadeConfig: retryCfg.cascadeConfig,
        diskCount: diskOrdinal,
        minStepIdx: Math.max(rawTrajBaselineLen, lastOutcomeStep + 1),
      }, { fetchImpl, homeDir, log });
      actualModel = retryCfg.resolvedModelId;
      pendingArchivePromise = setClientConversationArchived(endpoint, convId, true, {
        title: freshTitle || convTitle,
        tags: ['qq-cat'],
        fetchImpl,
        log,
      });
      await runPollLoop();
    }
  }

  // 把未配对完的挂起工具调用收尾，避免 live 视图残留卡住状态
  while (pendingToolBatch.length > 0) {
    const item = pendingToolBatch.shift();
    onToolResult?.(item.syntheticStep, item.rawName, { error: '客户端未返回已确认的工具结果' }, true);
  }

  // 若开局异步静默归档因 StartCascade 刚创建尚未持久化而失败，或回合途中曾因等授权临时浮现，结束后统一归档隐藏
  if (convId && (unarchivedForApproval || pendingArchivePromise)) {
    const firstArchRes = pendingArchivePromise ? await pendingArchivePromise.catch(() => null) : null;
    if (unarchivedForApproval || !firstArchRes?.ok) {
      await setClientConversationArchived(endpoint, convId, true, {
        title: freshTitle || convTitle,
        tags: ['qq-cat'],
        fetchImpl,
        log,
      });
    }
  }

  if (!turnState?.aborted && lastSystemError) {
    const error = new Error(lastSystemError);
    error.toolFailed = lastErrorIsTool;
    throw error;
  }

  return {
    conversationId: convId,
    model: actualModel,
    outcome: sawPlannerSuccess ? 'completed' : 'empty',
    response: finalResponseText,
    lastStepPromptTokens,
    usage: (totalInputTokens || totalCacheReadTokens || totalCacheWriteTokens || totalOutputTokens || totalThinkingTokens)
      ? {
          input_tokens: totalInputTokens,
          uncached_input_tokens: totalInputTokens,
          cache_read_tokens: totalCacheReadTokens,
          cache_write_tokens: totalCacheWriteTokens,
          output_tokens: totalOutputTokens,
          thinking_tokens: totalThinkingTokens,
          total_tokens: totalInputTokens + totalCacheReadTokens + totalCacheWriteTokens + totalOutputTokens + totalThinkingTokens,
        }
      : undefined,
  };
}

function lastTranscriptPromptTokens(data, discardFirstLine = false) {
  const lines = data.split('\n');
  for (let i = lines.length - 1; i >= (discardFirstLine ? 1 : 0); i -= 1) {
    const line = lines[i];
    if (!line.includes('"PLANNER_RESPONSE"')) continue;
    const entry = parseTranscriptLine(line);
    if (entry?.type === 'PLANNER_RESPONSE') {
      const tokens = agyPromptTokens(normalizeAgyUsage(entry.usage || entry, entry.model));
      return tokens;
    }
  }
  return null;
}

/** Recover the latest measured prompt size, including records larger than the fast tail read. */
export function probeTranscriptLastPromptTokens(conversationId, homeDir = os.homedir()) {
  const cid = String(conversationId || '').trim();
  if (!cid || cid === '.' || cid === '..' || /[/\\]/.test(cid)) return 0;
  const candidates = [];
  for (const product of DAEMON_PRODUCT_DIRS) {
    const logDir = path.join(homeDir, '.gemini', product, 'brain', cid, '.system_generated', 'logs');
    for (const name of ['transcript_full.jsonl', 'transcript.jsonl']) {
      const file = path.join(logDir, name);
      try {
        const stat = fs.statSync(file);
        if (stat.isFile() && stat.size > 0) candidates.push({ file, modifiedAt: stat.mtimeMs });
      } catch {}
    }
  }

  candidates.sort((a, b) => b.modifiedAt - a.modifiedAt);
  for (const { file } of candidates) {
    let fd;
    try {
      fd = fs.openSync(file, 'r');
      const size = fs.fstatSync(fd).size;
      const start = Math.max(0, size - 24 * 1024);
      const tail = readBytes(fd, start, size - start).toString('utf8');
      const fast = lastTranscriptPromptTokens(tail, start > 0);
      if (fast != null) return fast;
      if (start > 0) {
        const recovered = lastTranscriptPromptTokens(fs.readFileSync(fd, 'utf8'));
        if (recovered != null) return recovered;
      }
    } catch {
      // A writer may rotate the file between stat and open.
    } finally {
      if (fd !== undefined) fs.closeSync(fd);
    }
  }
  return 0;
}

/**
 * 在指定 Language Server 端点上设置客户端会话的归档/取消归档状态（双协议降级）：
 * 1. `product.v1.ConversationService/UpdateConversation`（标准 Hub 会话）；
 * 2. `exa.language_server_pb.LanguageServerService/UpdateConversationAnnotations`（经典 IDE / StartCascade 兜底通道）。
 */
export async function setClientConversationArchived(
  endpoint,
  conversationId,
  archived = true,
  { title = '', tags = ['qq-cat'], fetchImpl = fetch, log = () => {} } = {},
) {
  const cid = String(conversationId || '').trim();
  if (!cid || !endpoint) return { ok: false, method: 'none', error: 'missing endpoint or conversationId' };

  const annotations = {
    archived: Boolean(archived),
    ...(title ? { title } : {}),
    tags: Array.isArray(tags) && tags.length > 0 ? tags : ['qq-cat'],
  };
  let lastErr = '';

  try {
    const updRes = await callClientLsRpc(
      endpoint,
      'product.v1.ConversationService/UpdateConversation',
      { conversationId: cid, annotations },
      6000,
      fetchImpl,
    );
    if (updRes && typeof updRes === 'object' && Object.keys(updRes).length > 0) {
      return { ok: true, method: 'ConversationService/UpdateConversation' };
    }
    lastErr = 'UpdateConversation returned empty response';
  } catch (err) {
    lastErr = String(err?.message || err || '').slice(0, 160);
  }

  try {
    await callClientLsRpc(
      endpoint,
      'exa.language_server_pb.LanguageServerService/UpdateConversationAnnotations',
      { cascadeId: cid, annotations, mergeAnnotations: true },
      6000,
      fetchImpl,
    );
    return { ok: true, method: 'LanguageServerService/UpdateConversationAnnotations' };
  } catch (err) {
    lastErr = String(err?.message || err || '').slice(0, 160);
  }

  log(`[client-ls] 更新会话归档态 (${cid}, archived=${Boolean(archived)}) 失败: ${lastErr || 'unknown error'}`);
  return { ok: false, method: 'none', error: lastErr || 'unknown error' };
}

/**
 * 在指定 Language Server 端点上静默归档或清理客户端会话（三级降级）：
 * 1. `product.v1.ConversationService/UpdateConversation`（标准 Hub 会话）；
 * 2. `exa.language_server_pb.LanguageServerService/UpdateConversationAnnotations`（经典 IDE / StartCascade 兜底通道）；
 * 3. `exa.language_server_pb.LanguageServerService/DeleteCascadeTrajectory`（仅 `allowDeleteFallback=true` 时对已退役旧会话兜底删除）。
 */
export async function archiveClientConversationOnEndpoint(
  endpoint,
  conversationId,
  { title = '', tags = ['qq-cat'], allowDeleteFallback = false, fetchImpl = fetch, log = () => {} } = {},
) {
  const cid = String(conversationId || '').trim();
  if (!cid || !endpoint) return { ok: false, method: 'none', error: 'missing endpoint or conversationId' };

  const first = await setClientConversationArchived(endpoint, cid, true, { title, tags, fetchImpl, log });
  if (first.ok) return first;

  let lastErr = first.error || '';
  if (allowDeleteFallback) {
    try {
      await callClientLsRpc(
        endpoint,
        'exa.language_server_pb.LanguageServerService/DeleteCascadeTrajectory',
        { cascadeId: cid },
        6000,
        fetchImpl,
      );
      return { ok: true, method: 'LanguageServerService/DeleteCascadeTrajectory' };
    } catch (err) {
      lastErr = String(err?.message || err || '').slice(0, 160);
    }
  }

  log(`[client-ls] 静默归档会话失败 (${cid}): ${lastErr || 'unknown error'}`);
  return { ok: false, method: 'none', error: lastErr || 'unknown error' };
}

/**
 * 异步静默归档已因上下文定量换新而退役的客户端旧会话（支持经典版 StartCascade 通道降级与兜底清理）。
 */
export async function archiveClientConversationQuietly(
  conversationId,
  { fetchImpl = fetch, homeDir = os.homedir(), allowDeleteFallback = true, tags = ['qq-cat', 'rotated'], log = () => {} } = {},
) {
  const cid = String(conversationId || '').trim();
  if (!cid) return false;
  try {
    const ep = await discoverClientLanguageServer({ force: false, fetchImpl, homeDir });
    if (!ep) return false;
    const res = await archiveClientConversationOnEndpoint(ep, cid, {
      tags,
      allowDeleteFallback,
      fetchImpl,
      log,
    });
    return Boolean(res?.ok);
  } catch {
    return false;
  }
}

/**
 * 判断一次 call_mcp_tool 的报错是否属于真正的 MCP 服务缺失或连接/传输故障，
 * 避免工具正常的业务规则拒绝（如 qq_mark_read 沉睡前观察窗口拒绝、钩子拦截、未开启工具等）误触发客户端全量刷新 MCP。
 */
export function shouldRefreshMcpOnToolError(outputText = '') {
  const txt = String(outputText || '').trim();
  if (!txt) return false;
  if (/blocked by hook|permission_denied|标记已读失败|不能通过\s*qq_mark_read|agent token 无效|工具未启用|不在当前模式允许范围|参数错误|不能为空|过于频繁|已达.*上限/i.test(txt)) {
    return false;
  }
  return /(?:mcp\s+)?server\b.*not found|unknown\s+(?:mcp\s+)?server|tool\b.*not found|unknown\s+tool|client\s+closed|connection\s+closed|transport\s+closed|not\s+connected|not\s+initialized|failed\s+to\s+(?:connect|start|initialize)|econnrefused|econnreset|socket\s+hang\s+up|broken\s+pipe|\beof\b|spawn\b.*\benoent\b/i.test(txt);
}
