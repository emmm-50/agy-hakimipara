/**
 * 用量分析（Token / Prompt Audit）与系统版本 HTTP 路由模块 (src/routes/usage-and-system.js)
 */
import { estimatePreToggleSavings } from '../prompt-audit.js';

/**
 * 创建用量账本、Prompt 构成剖析与系统版本路由处理器。
 * @param {object} ctx
 */
export function createUsageAndSystemRoutes(ctx) {
  const {
    getCfg,
    CODE_ROOT,
    tokenLedger,
    promptAudit,
    runtimeMetrics,
    silenceJudge,
    getDefaultModel,
    priceTable,
    getLocalVersionInfo,
    getInstalledPluginDir,
    log,
  } = ctx;

  return async function handleUsageAndSystemRoutes(req, _res, url, { sendJson }) {
    const cfg = getCfg();

    const buildSavingsSnapshot = (searchParams = null) => {
      const overrides = {};
      if (searchParams) {
        const dt = Number(searchParams.get('dailyTurns'));
        if (Number.isFinite(dt) && dt > 0) overrides.dailyTurns = dt;
        const sm = String(searchParams.get('silenceMode') ?? '').trim();
        if (['off', 'shadow', 'active'].includes(sm)) overrides.silenceMode = sm;
        const mct = Number(searchParams.get('maxContextTokens'));
        if (Number.isFinite(mct) && mct > 0) overrides.maxContextTokens = mct;
      }
      return estimatePreToggleSavings({
        cfg,
        auditReport: promptAudit?.getReport?.({ limit: 20 }) || null,
        runtimeMetrics: runtimeMetrics?.getSnapshot?.() || null,
        silenceStats: silenceJudge?.getStats?.() || null,
        priceTable,
        modelId: typeof getDefaultModel === 'function' ? getDefaultModel() : (cfg?.agy?.model || ''),
        overrides,
      });
    };

    if (req.method === 'GET' && url.pathname === '/api/usage/prompt-audit') {
      if (req.headers['x-agent-token'] || req.headers['x-agent-call'] !== undefined) {
        sendJson({ ok: false, error: '该接口仅控制台可用' }, 403);
        return true;
      }
      const key = String(url.searchParams.get('key') ?? '').trim();
      const limit = Math.min(40, Math.max(1, Number(url.searchParams.get('limit')) || 20));
      sendJson({ ok: true, ...promptAudit.getReport({ key, limit }), savingsEstimate: buildSavingsSnapshot(null) });
      return true;
    }

    if (req.method === 'GET' && url.pathname === '/api/usage/savings-estimate') {
      if (req.headers['x-agent-token'] || req.headers['x-agent-call'] !== undefined) {
        sendJson({ ok: false, error: '该接口仅控制台可用' }, 403);
        return true;
      }
      sendJson({ ok: true, ...buildSavingsSnapshot(url.searchParams) });
      return true;
    }

    if (url.pathname === '/api/tokens/summary' || url.pathname.startsWith('/api/tokens/')) {
      if (req.headers['x-agent-token']) {
        sendJson({ ok: false, error: '该接口仅控制台可用' }, 403);
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/tokens/summary') {
        const limit = Math.min(500, Math.max(1, Number(url.searchParams.get('limit')) || 200));
        sendJson({ ...tokenLedger.summary({ limit }), ledger: tokenLedger.stats() });
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/tokens/series') {
        const hours = Math.min(24 * 90, Math.max(1, Number(url.searchParams.get('hours')) || 24));
        const maxBuckets = Math.min(120, Math.max(6, Number(url.searchParams.get('buckets')) || 48));
        sendJson(tokenLedger.series({ hours, maxBuckets }));
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/tokens/turns') {
        const key = String(url.searchParams.get('key') ?? '').trim();
        const limit = Math.min(1000, Math.max(1, Number(url.searchParams.get('limit')) || 200));
        const detail = tokenLedger.conversation(key, { turnLimit: limit });
        if (!detail) {
          sendJson({ ok: false, error: '未找到该会话的用量记录' }, 404);
          return true;
        }
        sendJson(detail);
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/tokens/recent') {
        const limit = Math.min(500, Math.max(1, Number(url.searchParams.get('limit')) || 50));
        sendJson({ ok: true, symbol: priceTable.symbol, entries: tokenLedger.recent(limit) });
        return true;
      }
      if (req.method === 'POST' && url.pathname === '/api/tokens/reset') {
        tokenLedger.reset();
        log('控制台：token 用量账本已重置');
        sendJson({ ok: true });
        return true;
      }
      sendJson({ ok: false, error: 'not found' }, 404);
      return true;
    }

    if (url.pathname.startsWith('/api/system/')) {
      if (req.headers['x-agent-token'] || req.headers['x-agent-call'] !== undefined) {
        sendJson({ ok: false, error: '该接口仅控制台管理员可用' }, 403);
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/system/version') {
        sendJson({ ok: true, local: getLocalVersionInfo(CODE_ROOT), installedDir: getInstalledPluginDir() });
        return true;
      }
      // 旧版控制台也不能触发远程检查、写入或重启。
      if (['/api/system/update-check', '/api/system/update-apply', '/api/system/update-notify-config'].includes(url.pathname)) {
        sendJson({ ok: false, error: '定制版已关闭在线更新，请手动安装定制版。' }, 403, { safeError: true });
        return true;
      }
      if (req.method === 'GET' && url.pathname === '/api/system/update-progress') {
        const cur = globalThis.__qqCatUpdateProgress || {
          running: false,
          stage: 'idle',
          percent: 0,
          detail: '',
          speedBps: 0,
          downloadedBytes: 0,
          totalBytes: 0,
          lastDataAt: 0,
          ok: null,
          error: '',
          updatedAt: 0,
        };
        sendJson({ ok: true, progress: { ...cur } });
        return true;
      }
    }

    return false;
  };
}
