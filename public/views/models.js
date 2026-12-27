// ── 模型与思考强度配置 ──────────────────────────────────────────────────────
let currentBackend = 'agy-cli';
let currentLiveModel = '';
let currentLiveEffort = '';
let currentActiveTurns = 0;
let lastKnownStatus = null;

function formatModelBadge(model, effort) {
  const m = String(model || '').trim();
  const e = String(effort || '').trim();
  if (!m) return '模型未指定';
  return e && e !== 'none' ? `${m} · ${e}` : m;
}

function updateLiveModelChip(model, effort) {
  if (model) currentLiveModel = String(model);
  if (effort !== undefined) currentLiveEffort = String(effort);
  const chip = document.getElementById('liveCurrentModel');
  if (chip) chip.textContent = formatModelBadge(currentLiveModel, currentLiveEffort);
}

function updateLiveActiveBadge(count) {
  const n = Math.max(0, Number(count) || 0);
  currentActiveTurns = n;
  const badge = document.getElementById('liveActiveCount');
  if (badge) {
    badge.textContent = String(n);
    badge.classList.toggle('live-busy', n > 0);
    badge.title = n > 0 ? `${n} 个回合正在思考中` : '当前无活跃回合';
  }
}

function engineName(backend) {
  return { agy: 'AGY', codex: 'Codex', dsh: 'DSH' }[backend] || '推理引擎';
}

function applyBackendBranding(status) {
  const name = engineName(status.modelBackend);
  document.getElementById('brandSubtitle').textContent = name;
  document.getElementById('metricDshLabel').textContent = status.modelBackend ? name + ' 推理引擎' : name;
}

function engineSummary({ backend, model, effort }) {
  if (!backend) return '未配置';
  if (!model) return backend === 'agy' ? 'AGY · 原有模型配置' : engineName(backend);
  if (backend === 'agy' && /-(low|medium|high|xhigh|max)$/.test(model)) return 'AGY · ' + model;
  const level = effort && effort !== 'none' ? effort : '跟随模型';
  return [engineName(backend), model, level].join(' · ');
}

const engine = {
  backend: document.getElementById('engineBackend'),
  model: document.getElementById('engineModel'),
  effort: document.getElementById('engineEffort'),
  save: document.getElementById('engineSave'),
  discard: document.getElementById('engineDiscard'),
  restart: document.getElementById('engineRestart'),
  reload: document.getElementById('engineReload'),
  catalog: document.getElementById('engineCatalog'),
  message: document.getElementById('engineMessage'),
  agyMode: document.getElementById('obAgyBackendMode'),
  agySave: document.getElementById('obSaveAgyBinBtn'),
  agyPanel: document.getElementById('agyModelPanel'),
};
let engineConfig = null;

function engineSelection() {
  const backend = engine.backend.value;
  return backend === 'agy' ? { backend } : { backend, model: engine.model.value, effort: engine.effort.value };
}

function sameEngine(a, b) {
  return a.backend === b.backend && (a.backend === 'agy' ||
    (a.model === b.model && (a.effort || 'none') === (b.effort || 'none')));
}

function syncEngineFields(source) {
  const cfg = engineConfig;
  const backend = engine.backend.value;
  const choice = cfg.choices.find(item => item.backend === backend);
  const saved = cfg.pending?.backend === backend ? cfg.pending : cfg;
  const agy = backend === 'agy';
  const editable = cfg.canSelect && choice?.available;
  if (source === engine.backend) {
    engine.model.replaceChildren(...(choice?.models || []).map(item => new Option(item.id, item.id)));
    if (saved.backend === backend && choice?.models.some(item => item.id === saved.model)) {
      engine.model.value = saved.model;
    }
  }
  if (source !== engine.effort) {
    const levels = choice?.models.find(item => item.id === engine.model.value)?.efforts || [];
    const level = saved.backend === backend && saved.model === engine.model.value ? saved.effort || 'none' : 'none';
    engine.effort.replaceChildren(...levels.map(id => new Option(id === 'none' ? '跟随模型' : id, id)));
    if (levels.includes(level)) engine.effort.value = level;
  }
  document.getElementById('engineModelField').hidden = agy || !choice;
  document.getElementById('engineEffortField').hidden = agy || !choice;
  engine.catalog.hidden = agy || !editable || !choice?.canProbe;
  engine.model.disabled = !editable || !choice?.models.length;
  engine.effort.disabled = !editable || !engine.effort.options.length;
  engine.agyPanel.hidden = !(agy && cfg.backend === 'agy');
  if (!engine.agyPanel.hidden) requestAnimationFrame(() => syncLiquidEffortThumb({ immediate: true }));
  const selection = engineSelection();
  const current = sameEngine(selection, cfg);
  const unchanged = sameEngine(selection, cfg.pending || cfg);
  engine.save.hidden = agy && current;
  engine.save.disabled = choice?.preview || !editable || current || unchanged || (!agy && (!selection.model || !selection.effort));
  const notes = [];
  if (!cfg.canSelect) notes.push('当前仅可查看全局配置。');
  else if (current && cfg.pending) notes.push('要保留当前配置，请撤销待生效配置。');
  else if (agy && !current) notes.push('重启桥接后恢复原有 AGY 配置，届时可在这里调整模型和思考强度。');
  else if (!backend) notes.push('请选择要用于全部会话的后端。');
  else if (choice?.preview) notes.push('Codex 内置模型预览。请为哈基米单独登录后刷新，当前不能保存。');
  else if (!agy && !choice?.models.length) notes.push('暂未取得该后端的模型，请检查独立登录后刷新。');
  else if (!agy && !unchanged) notes.push('所有会话共用同一后端。保存后需手动重启桥接才会生效。');
  else if (!agy) notes.push(choice.cached ? '上次读取的模型库，实际可用性取决于该会话的登录和额度。' : '使用本机授权的模型清单。');
  if (cfg.canSelect && cfg.choices.some(item => !item.available)) notes.push('未配置的后端需单独授权程序并准备登录。');
  document.getElementById('engineNote').textContent = notes.join('');
}

function renderEngineConfig(cfg) {
  engineConfig = cfg;
  const target = cfg.pending || cfg;
  document.getElementById('engineCurrent').textContent = engineSummary(cfg);
  document.getElementById('enginePending').hidden = !cfg.pending;
  document.getElementById('engineNext').textContent = cfg.pending ? engineSummary(cfg.pending) : '';
  engine.discard.disabled = engine.restart.disabled = !cfg.canSelect;
  engine.backend.replaceChildren(...cfg.choices.map(item => {
    const suffix = item.available || item.backend === cfg.backend ? '' : '（未配置）';
    const option = new Option(engineName(item.backend) + suffix, item.backend);
    option.disabled = !item.available;
    return option;
  }));
  if (!target.backend) engine.backend.prepend(new Option('请选择后端', ''));
  engine.backend.value = target.backend || '';
  engine.backend.disabled = !cfg.canSelect;
  document.querySelector('#engineEditor .engine-fields').hidden = !cfg.canSelect;
  engine.agyMode.value = cfg.backendMode;
  engine.agyMode.disabled = engine.agySave.disabled = cfg.readOnly || !cfg.binaryExists;
  document.getElementById('obAgyBinStatus').textContent = !cfg.binaryExists ? '未找到已授权的程序' : cfg.readOnly ? '只读' : '';
  document.getElementById('engineEditor').hidden = false;
  syncEngineFields(engine.backend);
  if (cfg.backend !== 'agy') updateLiveModelChip(cfg.model, cfg.effort || 'none');
}

async function refreshEngineConfig(body) {
  if (engine.reload.disabled) return;
  engine.reload.disabled = true;
  document.getElementById('section-engine').inert = true;
  engine.message.className = 'meta';
  engine.message.textContent = body ? '保存中…' : '读取中…';
  try {
    const cfg = await api('/api/agy/config', body ? 'POST' : 'GET', body);
    if (!cfg?.ok || !Array.isArray(cfg.choices)) {
      const reason = {
        model_selection_denied: '所选配置不可用，请刷新配置后重试',
        session_busy: '请等待当前回合结束后再试',
        console_denied: '当前控制台没有操作权限',
        profile_changed: '当前副本已切换，请重新打开控制台',
        settings_store_failed: '无法写入私有配置',
      };
      throw new Error(reason[cfg?.error] || cfg?.error || '无法获取后端选项');
    }
    renderEngineConfig(cfg);
    engine.message.textContent = !body ? '' : body.discard ? '已撤销，当前配置保持不变。'
      : body.backendMode ? 'AGY 调用方式已保存。' : '已保存，重启桥接后生效。';
    if (cfg.backend === 'agy') await refreshDshModel();
    if (currentConsolePage === 'models') await loadSelectedCatalog();
  } catch (error) {
    engine.message.textContent = (body ? '保存失败，' : '读取失败，') + (error?.message ?? error);
    engine.message.className = 'meta err';
    if (!engineConfig) document.getElementById('engineCurrent').textContent = '状态未知';
  } finally {
    document.getElementById('section-engine').inert = false;
    engine.reload.disabled = false;
  }
}

async function loadSelectedCatalog(force = false) {
  const backend = engine.backend.value;
  const option = engineConfig?.choices.find(item => item.backend === backend);
  if (!option?.canProbe || !engineConfig.canSelect || (!force && option.cached)) return;
  if (backend === 'agy') {
    if (engineConfig.backend === 'agy') await refreshDshModel(true);
    return;
  }
  const panel = document.getElementById('section-engine');
  const previous = panel.inert;
  panel.inert = true;
  engine.message.textContent = '正在读取 ' + engineName(backend) + ' 模型…';
  try {
    const result = await api('/api/agy/config?refresh=' + encodeURIComponent(backend));
    if (!result?.ok) throw new Error(catalogError(result?.error));
    if (result.preview) {
      option.models = Object.entries(result.preview).map(([id, efforts]) => ({ id, efforts }));
      option.preview = true;
      option.cached = false;
    } else {
      engineConfig.choices = result.choices;
    }
    const old = engine.model.value;
    const level = engine.effort.value;
    syncEngineFields(engine.backend);
    if (old && [...engine.model.options].some(o => o.value === old)) {
      engine.model.value = old;
      syncEngineFields(engine.model);
      if ([...engine.effort.options].some(o => o.value === level)) engine.effort.value = level;
      syncEngineFields(engine.effort);
    }
    engine.message.textContent = result.preview ? '' : '已读取 ' + engine.model.options.length + ' 个模型。';
    engine.message.className = 'meta ok';
  } catch (error) {
    engine.message.textContent = '刷新失败，' + error.message + '。原配置未更改。';
    engine.message.className = 'meta err';
  } finally {
    panel.inert = previous;
  }
}

function catalogError(code) {
  return ({
    catalog_login_required: '请检查该会话的独立 Codex 登录和配置目录',
    missing_dsh_key: '尚未配置该会话的 DSH 密钥',
    invalid_dsh_key: '请检查 DSH 密钥文件及权限',
    catalog_not_configured: '请先配置独立登录和模型库来源会话',
    catalog_busy: '已有模型库正在刷新',
    catalog_failed: '请检查登录或网络连接',
    invalid_catalog: '返回的模型列表不可用',
    catalog_timeout: '读取超时',
    console_denied: '当前控制台没有刷新权限',
  })[code] || code || '无法读取模型库';
}

engine.catalog.addEventListener('click', () => loadSelectedCatalog(true));
for (const control of [engine.backend, engine.model, engine.effort]) {
  control.addEventListener('change', () => {
    engine.message.textContent = '';
    syncEngineFields(control);
    if (control === engine.backend) void loadSelectedCatalog();
  });
}
engine.reload.addEventListener('click', () => refreshEngineConfig());
engine.save.addEventListener('click', () => refreshEngineConfig(engineSelection()));
engine.discard.addEventListener('click', () => refreshEngineConfig({ discard: true }));
engine.agySave.addEventListener('click', () => refreshEngineConfig({ backendMode: engine.agyMode.value }));

let portableModelReadOnly = true;
document.getElementById('dshEffortSave').disabled = true;
const MS_EFFORT_DEFS = [
  { id: 'none', icon: '◎', title: '跟随模型', desc: '不指定思考强度' },
  { id: 'low',    icon: '⚡', title: '低 · Low',    desc: '直觉秒回 · 高频水群闲聊' },
  { id: 'medium', icon: '⚖️', title: '中 · Medium', desc: '均衡推荐 · 兼顾网感与速度' },
  { id: 'high',   icon: '🧠', title: '高 · High（🐢 重型慢速）',   desc: '深度思考 · 群聊较慢（适合复杂查证）' },
  { id: 'xhigh',  icon: '🌌', title: '极高 · XHigh（🐢 重型慢速）', desc: '超深推演 · 群聊很慢（旗舰高难预算）' },
  { id: 'max',    icon: '🔥', title: '最大 · Max',   desc: '满血极限思考预算' },
];

const MS_FAMILY_DESCRIPTIONS = {
  'gemini-4-neon': '旗舰高频群聊主力 · 反应敏锐懂梗',
  'gemini-4-carbon': '全能深度均衡 · 长上下文最稳',
  'gemini-4-argon': '严谨逻辑推理 · 深度事实核查',
  'gemini-4-hydrogen': '高性价比全能主力 · 日常挂机推荐',
  'gemini-3.8-flash': '轻量极速秒回 · 日常挂机最省',
  'claude-opus-5-5': '殿堂级细腻文笔 · 极高活人角色感',
  'claude-sonnet-5-5': '自然灵动口语 · 均衡角色扮演',
  'gemini-pro-orchestrator-neon': '多步任务编排路由 · Neon 内核',
  'gemini-pro-orchestrator': '多步任务编排路由 · Carbon 内核',
  'gemini-pro-orchestrator-argon': '多步任务编排路由 · Argon 内核',
  'gpt-oss-120b': '120B 开源大参数对话模型',
};

let msGroupVariants = false;
let msFamilies = [];
let msSelectedBaseId = '';
let msSelectedEffort = 'medium';
let msVendorFilter = 'all';
let msAdvertisedEfforts = ['low', 'medium', 'high', 'xhigh'];

const GEMINI_LOGO_SVG = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><defs><clipPath id="g"><path d="M12 1C12.35 6.8 17.2 11.65 23 12C17.2 12.35 12.35 17.2 12 23C11.65 17.2 6.8 12.35 1 12C6.8 11.65 11.65 6.8 12 1Z"/></clipPath><radialGradient id="gr" cx=".5" cy=".08" r=".65"><stop offset="0" stop-color="#EA4335"/><stop offset="1" stop-color="#EA4335" stop-opacity="0"/></radialGradient><radialGradient id="gy" cx=".08" cy=".5" r=".65"><stop offset="0" stop-color="#FBBC04"/><stop offset="1" stop-color="#FBBC04" stop-opacity="0"/></radialGradient><radialGradient id="gg" cx=".5" cy=".92" r=".65"><stop offset="0" stop-color="#34A853"/><stop offset="1" stop-color="#34A853" stop-opacity="0"/></radialGradient><radialGradient id="gb" cx=".92" cy=".5" r=".65"><stop offset="0" stop-color="#4285F4"/><stop offset="1" stop-color="#4285F4" stop-opacity="0"/></radialGradient></defs><g clip-path="url(#g)"><rect width="24" height="24" fill="#4285F4"/><rect width="24" height="24" fill="url(#gy)"/><rect width="24" height="24" fill="url(#gg)"/><rect width="24" height="24" fill="url(#gr)"/><rect width="24" height="24" fill="url(#gb)"/></g></svg>');
const CLAUDE_LOGO_SVG = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#D97757" stroke-width="1.9" stroke-linecap="round"><path d="M12 2.2V8.2M12 15.8V21.8M2.2 12H8.2M15.8 12H21.8M5.1 5.1L9.3 9.3M14.7 14.7L18.9 18.9M18.9 5.1L14.7 9.3M9.3 14.7L5.1 18.9M8.3 3.1L10.5 8.5M13.5 15.5L15.7 20.9M20.9 8.3L15.5 10.5M8.5 13.5L3.1 15.7M15.7 3.1L13.5 8.5M10.5 15.5L8.3 20.9M20.9 15.7L15.5 13.5M8.5 10.5L3.1 8.3"/></svg>');

const MS_VENDOR_LOGOS = {
  gemini: GEMINI_LOGO_SVG,
  claude: CLAUDE_LOGO_SVG,
};

function splitModelAndEffort(rawId, rawName = '') {
  const id = String(rawId || '').trim();
  const m = id.match(/^(.*?)-(low|medium|high|xhigh|max)$/i);
  const baseId = m && msGroupVariants ? m[1] : id;
  const suffixEffort = m ? m[2].toLowerCase() : '';
  // Strip trailing " (Low)" / " (Medium)" / " (High)" / " (XHigh)" / " - High" from display name!
  let cleanName = String(rawName === id ? baseId : rawName || baseId)
    .replace(/\s*[\(\[（【]\s*(?:low|medium|high|xhigh|max|低|中|高|极高|最大)\s*[\)\]）】]\s*$/i, '')
    .replace(/\s+-\s+(?:low|medium|high|xhigh|max)\s*$/i, '')
    .trim();
  if (!cleanName) cleanName = baseId;
  if (msGroupVariants && cleanName === baseId) {
    cleanName = baseId.replace(/(\d)-(\d)/g, '$1.$2').split('-')
      .map(word => word.charAt(0).toUpperCase() + word.slice(1)).join(' ');
  }
  const lowBase = baseId.toLowerCase();
  let vendor = 'other';
  let vendorIcon = '';
  let vendorText = '◎ 其他';
  if (lowBase.includes('gemini')) {
    vendor = 'gemini';
    if (lowBase.includes('orchestrator')) {
      vendorText = '◎ Orchestrator';
    } else {
      vendorIcon = 'gemini';
      vendorText = 'Google';
    }
  } else if (lowBase.includes('claude')) {
    vendor = 'claude';
    vendorIcon = 'claude';
    vendorText = 'Anthropic';
  } else if (lowBase.includes('gpt')) {
    vendor = 'other';
    vendorText = '◇ GPT';
  }
  return { id, baseId, suffixEffort, cleanName, vendor, vendorIcon, vendorText, vendorLabel: vendorText };
}

function buildModelFamilies(models, currentFullModel) {
  const map = new Map();
  const list = Array.isArray(models) ? models.filter((x) => x && x.id) : [];
  for (const item of list) {
    const sp = splitModelAndEffort(item.id, item.name);
    if (sp.suffixEffort && list.some(x => x.id === sp.baseId)) { sp.baseId = sp.id; sp.cleanName = sp.id; }
    let fam = map.get(sp.baseId);
    if (!fam) {
      fam = {
        baseId: sp.baseId,
        cleanName: sp.cleanName,
        vendor: sp.vendor,
        vendorIcon: sp.vendorIcon,
        vendorText: sp.vendorText,
        vendorLabel: sp.vendorLabel,
        desc: MS_FAMILY_DESCRIPTIONS[sp.baseId.toLowerCase()] || String(item.group || '通用对话与推理模型'),
        variants: {},
        standaloneId: '',
      };
      map.set(sp.baseId, fam);
    }
    if (sp.suffixEffort) {
      fam.variants[sp.suffixEffort] = sp.id;
    } else {
      fam.standaloneId = sp.id;
    }
  }
  const curSp = splitModelAndEffort(currentFullModel, currentFullModel);
  // 仅当后端尚未返回任何可用模型清单（离线空表）时才用当前配置模型兜底；
  // 若已拿到当前账号真实可用模型列表，绝不把已下架或无权限的旧模型伪造成「自定义模型」卡片误导用户！
  if (list.length === 0 && curSp.baseId && !map.has(curSp.baseId)) {
    const extraFam = {
      baseId: curSp.baseId,
      cleanName: curSp.cleanName,
      vendor: curSp.vendor,
      vendorIcon: curSp.vendorIcon,
      vendorText: curSp.vendorText,
      vendorLabel: curSp.vendorLabel,
      desc: '当前配置模型',
      variants: curSp.suffixEffort ? { [curSp.suffixEffort]: curSp.id } : {},
      standaloneId: curSp.suffixEffort ? '' : curSp.id,
    };
    map.set(curSp.baseId, extraFam);
  }
  return [...map.values()];
}

function getStandaloneSupportedEfforts() { return msAdvertisedEfforts; }

function syncResolvedModelInputs() {
  const fam = msFamilies.find((f) => f.baseId === msSelectedBaseId) || msFamilies[0];
  let finalModelId = msSelectedBaseId;
  let finalEffort = msSelectedEffort || 'medium';
  if (fam) {
    const varKeys = Object.keys(fam.variants);
    if (varKeys.length > 0) {
      if (!fam.variants[finalEffort]) {
        const order = (finalEffort === 'max' || finalEffort === 'xhigh')
          ? ['xhigh', 'high', 'medium', 'low', 'max']
          : (finalEffort === 'low' ? ['low', 'medium', 'high', 'xhigh', 'max'] : ['medium', 'high', 'low', 'xhigh', 'max']);
        finalEffort = order.find((k) => Boolean(fam.variants[k])) || varKeys[0];
        msSelectedEffort = finalEffort;
      }
      finalModelId = fam.variants[finalEffort];
    } else {
      const allowed = getStandaloneSupportedEfforts(fam);
      if (!allowed.includes(finalEffort)) {
        finalEffort = allowed.includes('none') ? 'none' : allowed[0];
        msSelectedEffort = finalEffort;
      }
      finalModelId = fam.standaloneId || fam.baseId;
    }
  }
  const hidModel = document.getElementById('dshModelSelect');
  const hidEffort = document.getElementById('dshEffortSelect');
  const prevEl = document.getElementById('msResolvedIdPreview');
  if (hidModel) hidModel.value = finalModelId;
  if (hidEffort) hidEffort.value = finalEffort;
  if (prevEl) {
    prevEl.textContent = finalModelId ? `${finalModelId} (effort=${finalEffort})` : '—';
  }
}

const __reducedMotionQuery = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;

function pulseElementClass(el, cls = 'is-just-selected', dur = 600) {
  if (!el || (__reducedMotionQuery && __reducedMotionQuery.matches)) return;
  if (el.__msPulseTimer) clearTimeout(el.__msPulseTimer);
  el.classList.remove(cls);
  void el.offsetWidth;
  el.classList.add(cls);
  el.__msPulseTimer = setTimeout(() => {
    el.classList.remove(cls);
    el.__msPulseTimer = null;
  }, dur);
}

function renderModelStudioUI({ reason = 'init' } = {}) {
  const grid = document.getElementById('msModelGrid');
  const track = document.getElementById('msEffortTrack');
  const hint = document.getElementById('msEffortSupportHint');
  const prevEl = document.getElementById('msResolvedIdPreview');
  const beforePreview = prevEl ? prevEl.textContent : '';
  if (!grid || !track) return;

  syncResolvedModelInputs();
  const curFam = msFamilies.find((f) => f.baseId === msSelectedBaseId) || null;

  // 自动隐藏当前账号根本没有可用模型的厂商筛选胶囊（例如仅开放 4h 的学生账号直接隐藏 Claude / 其他胶囊）
  const presentVendors = new Set(msFamilies.map((f) => f.vendor));
  document.querySelectorAll('#msVendorTabs [data-ms-vendor]').forEach((tabBtn) => {
    const v = tabBtn.dataset.msVendor || 'all';
    if (v === 'all') {
      tabBtn.hidden = false;
    } else {
      tabBtn.hidden = !presentVendors.has(v);
    }
  });
  if (msVendorFilter !== 'all' && !presentVendors.has(msVendorFilter)) {
    msVendorFilter = 'all';
    document.querySelectorAll('#msVendorTabs [data-ms-vendor]').forEach((b) => {
      b.classList.toggle('active', b.dataset.msVendor === 'all');
    });
  }

  // 1. 按厂商分组分行（第一排 Gemini、第二排 Claude、若有其他则第三排）；点选模型时原地复用 DOM 保留动效
  const vendorOrder = msVendorFilter === 'all' ? ['gemini', 'claude', 'other'] : [msVendorFilter];
  const groupedRows = [];
  for (const v of vendorOrder) {
    const items = msFamilies.filter((f) => f.vendor === v);
    if (items.length > 0) groupedRows.push({ vendor: v, items });
  }
  const orderedFams = groupedRows.flatMap((g) => g.items);
  const existingCards = Array.from(grid.querySelectorAll('button.ms-model-card'));
  const sameModelLayout =
    orderedFams.length > 0 &&
    grid.dataset.vendorFilter === msVendorFilter &&
    existingCards.length === orderedFams.length &&
    existingCards.every((el, idx) => el.dataset.baseId === orderedFams[idx].baseId);

  if (!orderedFams.length) {
    delete grid.dataset.vendorFilter;
    grid.innerHTML = window.__msCatalogLoaded
      ? '<div class="meta">该分类下暂无可选模型</div>'
      : '<div class="meta">⏳ 正在读取可用基座模型库…</div>';
  } else if (sameModelLayout) {
    existingCards.forEach((btn, idx) => {
      const fam = orderedFams[idx];
      const isSel = fam.baseId === msSelectedBaseId;
      const wasSel = btn.classList.contains('is-selected');
      btn.classList.toggle('is-selected', isSel);
      btn.setAttribute('aria-checked', String(isSel));
      if (isSel && (!wasSel || reason === 'select-model')) {
        pulseElementClass(btn, 'is-just-selected', 620);
      }
    });
  } else {
    grid.replaceChildren();
    grid.dataset.vendorFilter = msVendorFilter;
    for (const group of groupedRows) {
      const rowEl = document.createElement('div');
      rowEl.className = 'ms-vendor-row';
      rowEl.dataset.vendorRow = group.vendor;
      for (const fam of group.items) {
        const varCount = Object.keys(fam.variants).length;
        const isSel = fam.baseId === msSelectedBaseId;
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.dataset.baseId = fam.baseId;
        btn.className = 'ms-model-card' + (isSel ? ' is-selected' : '');
        btn.setAttribute('role', 'radio');
        btn.setAttribute('aria-checked', String(isSel));

        const top = document.createElement('div');
        top.className = 'ms-card-top';
        const vTag = document.createElement('span');
        vTag.className = 'ms-vendor-tag ' + fam.vendor;
        const logoUrl = fam.vendorIcon ? MS_VENDOR_LOGOS[fam.vendorIcon] : '';
        if (logoUrl) {
          const logoImg = document.createElement('img');
          logoImg.className = 'ms-vendor-logo';
          logoImg.src = logoUrl;
          logoImg.alt = '';
          logoImg.setAttribute('aria-hidden', 'true');
          const labelSpan = document.createElement('span');
          labelSpan.textContent = fam.vendorText || fam.vendorLabel;
          vTag.append(logoImg, labelSpan);
        } else {
          vTag.textContent = fam.vendorText || fam.vendorLabel;
        }
        const rightWrap = document.createElement('span');
        rightWrap.className = 'ms-card-top-right';
        const tHint = document.createElement('span');
        tHint.className = 'ms-tier-hint';
        const tierCount = varCount > 0 ? varCount : getStandaloneSupportedEfforts(fam).length;
        tHint.textContent = `${tierCount} 档思考可选`;
        const chk = document.createElement('span');
        chk.className = 'ms-check-dot';
        chk.setAttribute('aria-hidden', 'true');
        chk.textContent = '✓';
        rightWrap.append(tHint, chk);
        top.append(vTag, rightWrap);

        const mName = document.createElement('div');
        mName.className = 'ms-model-name';
        mName.textContent = fam.cleanName;

        const mDesc = document.createElement('div');
        mDesc.className = 'ms-model-desc';
        mDesc.textContent = fam.desc;

        btn.append(top, mName, mDesc);
        btn.addEventListener('click', () => {
          const changedModel = msSelectedBaseId !== fam.baseId;
          msSelectedBaseId = fam.baseId;
          renderModelStudioUI({ reason: changedModel ? 'select-model' : 'reselect-model' });
        });
        rowEl.appendChild(btn);
      }
      grid.appendChild(rowEl);
    }
  }

  // 2. 原地复用或渲染独立思考程度档位卡
  const famVarKeys = curFam ? Object.keys(curFam.variants) : [];
  const isStandaloneOnly = Boolean(curFam && famVarKeys.length === 0);
  const standaloneEfforts = curFam ? getStandaloneSupportedEfforts(curFam) : ['low', 'medium', 'high', 'xhigh'];
  const activeSupportedKeys = !curFam
    ? ['low', 'medium', 'high', 'xhigh']
    : (isStandaloneOnly ? standaloneEfforts : famVarKeys);

  activeSupportedKeys.sort((a, b) => MS_EFFORT_DEFS.findIndex(d => d.id === a) - MS_EFFORT_DEFS.findIndex(d => d.id === b));
  if (hint) {
    const nextHint = curFam
      ? `「${curFam.cleanName}」支持独立切换 ${activeSupportedKeys.map(k => k === 'none' ? '跟随模型' : k.toUpperCase()).join(' / ')} 思考档位`
      : '';
    if (hint.textContent !== nextHint) {
      hint.textContent = nextHint;
      if (reason === 'select-model' && typeof window.animateSubPanel === 'function') {
        window.animateSubPanel(hint);
      }
    }
  }

  const effortsToRender = MS_EFFORT_DEFS.filter((def) => activeSupportedKeys.includes(def.id));
  track.style.setProperty('--ms-eff-cols', String(effortsToRender.length));

  let thumbEl = track.querySelector(':scope > .ms-lg-thumb');
  const existingPills = Array.from(track.querySelectorAll('button.ms-effort-pill'));
  const sameEffortLayout =
    Boolean(thumbEl) &&
    existingPills.length === effortsToRender.length &&
    existingPills.every((el, idx) => el.dataset.effortId === effortsToRender[idx].id);

  if (sameEffortLayout) {
    existingPills.forEach((pill, idx) => {
      const def = effortsToRender[idx];
      const supported = activeSupportedKeys.includes(def.id);
      const selected = msSelectedEffort === def.id && supported;
      pill.classList.toggle('is-selected', selected);
      pill.disabled = !supported;
      pill.setAttribute('aria-checked', String(selected));
      const sm = pill.querySelector('small');
      if (sm) sm.textContent = supported ? def.desc : '🔒 当前模型未开放';
    });
  } else {
    track.replaceChildren();
    thumbEl = document.createElement('div');
    thumbEl.className = 'ms-lg-thumb';
    thumbEl.setAttribute('aria-hidden', 'true');
    track.appendChild(thumbEl);

    for (const def of effortsToRender) {
      const supported = activeSupportedKeys.includes(def.id);
      const pill = document.createElement('button');
      pill.type = 'button';
      pill.dataset.effortId = def.id;
      const selected = msSelectedEffort === def.id && supported;
      pill.className = 'ms-effort-pill' + (selected ? ' is-selected' : '');
      pill.disabled = !supported;
      pill.setAttribute('role', 'radio');
      pill.setAttribute('aria-checked', String(selected));

      const st = document.createElement('strong');
      st.textContent = `${def.icon} ${def.title}`;
      const sm = document.createElement('small');
      sm.textContent = supported ? def.desc : '🔒 当前模型未开放';
      pill.append(st, sm);
      pill.addEventListener('click', () => {
        if (track.__suppressNextClick) {
          track.__suppressNextClick = false;
          return;
        }
        if (pill.disabled) return;
        msSelectedEffort = def.id;
        renderModelStudioUI({ reason: 'select-effort' });
      });
      track.appendChild(pill);
    }
  }

  // 驱动 Apple 液态玻璃水滴滑块二阶弹簧定位与拉伸形变
  syncLiquidEffortThumb({ immediate: reason === 'init' && !track.__lgThumbReady });

  if ((reason === 'select-model' || reason === 'select-effort') && prevEl && prevEl.textContent !== beforePreview) {
    if (typeof window.animateSubPanel === 'function') window.animateSubPanel(prevEl);
  }
}

// ── Apple iOS 26 液态玻璃水滴滑块物理引擎（2D 二阶胡克弹簧 + 速度耦合水滴拉长 + 无级拖拽吸附）──
const __lgSlider = {
  ready: false,
  raf: 0,
  lastT: 0,
  dragging: false,
  x: 0, y: 0, w: 0, h: 0,
  vx: 0, vy: 0, vw: 0, vh: 0,
  tx: 0, ty: 0, tw: 0, th: 0,
};

function stepLiquidEffortThumb(now) {
  const track = document.getElementById('msEffortTrack');
  const thumb = track && track.querySelector(':scope > .ms-lg-thumb');
  if (!track || !thumb || track.offsetParent === null) {
    __lgSlider.raf = 0;
    return;
  }

  const rawDt = (now - __lgSlider.lastT) / 1000;
  __lgSlider.lastT = now;
  const dt = Math.min(0.032, Math.max(0.001, rawDt || 0.016));
  const subDt = dt * 0.5;
  // 拖拽紧跟指针时采用高刚度跟手参数；松手/点选跳档时采用 iOS 经典柔韧过冲弹簧参数
  const k = __lgSlider.dragging ? 780 : 395;
  const c = __lgSlider.dragging ? 42 : 22.8;

  for (let s = 0; s < 2; s += 1) {
    __lgSlider.vx += (-k * (__lgSlider.x - __lgSlider.tx) - c * __lgSlider.vx) * subDt;
    __lgSlider.x += __lgSlider.vx * subDt;
    __lgSlider.vy += (-k * (__lgSlider.y - __lgSlider.ty) - c * __lgSlider.vy) * subDt;
    __lgSlider.y += __lgSlider.vy * subDt;
    __lgSlider.vw += (-k * (__lgSlider.w - __lgSlider.tw) - c * __lgSlider.vw) * subDt;
    __lgSlider.w += __lgSlider.vw * subDt;
    __lgSlider.vh += (-k * (__lgSlider.h - __lgSlider.th) - c * __lgSlider.vh) * subDt;
    __lgSlider.h += __lgSlider.vh * subDt;
  }

  // 速度耦合液态水滴拉伸形变（飞驰途中横向拉丝、纵向微收，拖拽按住时凸透镜浮起膨胀 4.5%）
  const speedX = Math.abs(__lgSlider.vx);
  const speedY = Math.abs(__lgSlider.vy);
  const dragBoost = __lgSlider.dragging ? 1.045 : 1.0;
  const sx = (1 + Math.min(0.115, speedX * 0.000105) - Math.min(0.045, speedY * 0.000075)) * dragBoost;
  const sy = (1 - Math.min(0.068, speedX * 0.000065) + Math.min(0.085, speedY * 0.000090)) * dragBoost;

  thumb.style.width = `${Math.max(20, __lgSlider.w).toFixed(2)}px`;
  thumb.style.height = `${Math.max(20, __lgSlider.h).toFixed(2)}px`;
  thumb.style.transform = `translate3d(${__lgSlider.x.toFixed(2)}px, ${__lgSlider.y.toFixed(2)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;

  const settled =
    !__lgSlider.dragging &&
    Math.abs(__lgSlider.x - __lgSlider.tx) < 0.08 &&
    Math.abs(__lgSlider.y - __lgSlider.ty) < 0.08 &&
    Math.abs(__lgSlider.w - __lgSlider.tw) < 0.08 &&
    Math.abs(__lgSlider.h - __lgSlider.th) < 0.08 &&
    speedX < 0.8 &&
    speedY < 0.8;

  if (settled) {
    __lgSlider.x = __lgSlider.tx;
    __lgSlider.y = __lgSlider.ty;
    __lgSlider.w = __lgSlider.tw;
    __lgSlider.h = __lgSlider.th;
    __lgSlider.vx = 0; __lgSlider.vy = 0; __lgSlider.vw = 0; __lgSlider.vh = 0;
    thumb.style.width = `${__lgSlider.w.toFixed(2)}px`;
    thumb.style.height = `${__lgSlider.h.toFixed(2)}px`;
    thumb.style.transform = `translate3d(${__lgSlider.x.toFixed(2)}px, ${__lgSlider.y.toFixed(2)}px, 0) scale(1, 1)`;
    __lgSlider.raf = 0;
  } else {
    __lgSlider.raf = requestAnimationFrame(stepLiquidEffortThumb);
  }
}

function wakeLiquidEffortThumb() {
  if (!__lgSlider.raf) {
    __lgSlider.lastT = performance.now();
    __lgSlider.raf = requestAnimationFrame(stepLiquidEffortThumb);
  }
}

function syncLiquidEffortThumb({ immediate = false } = {}) {
  const track = document.getElementById('msEffortTrack');
  const thumb = track && track.querySelector(':scope > .ms-lg-thumb');
  const activePill = track && track.querySelector('button.ms-effort-pill.is-selected');
  if (!track || !thumb || !activePill) return;
  // 页面处于其他导航视图（hidden）时直接退出，由 ResizeObserver 与 setConsolePage('overview') 在重新可见时单次校准，严禁挂载递归 rAF
  if (track.offsetParent === null || activePill.offsetWidth === 0) return;

  const nx = activePill.offsetLeft;
  const ny = activePill.offsetTop;
  const nw = activePill.offsetWidth;
  const nh = activePill.offsetHeight;
  __lgSlider.tx = nx;
  __lgSlider.ty = ny;
  __lgSlider.tw = nw;
  __lgSlider.th = nh;

  const reduced = Boolean(__reducedMotionQuery && __reducedMotionQuery.matches);
  if (immediate || !track.__lgThumbReady || reduced) {
    track.__lgThumbReady = true;
    __lgSlider.x = nx; __lgSlider.y = ny; __lgSlider.w = nw; __lgSlider.h = nh;
    __lgSlider.vx = 0; __lgSlider.vy = 0; __lgSlider.vw = 0; __lgSlider.vh = 0;
    thumb.style.width = `${nw}px`;
    thumb.style.height = `${nh}px`;
    thumb.style.transform = `translate3d(${nx}px, ${ny}px, 0) scale(1, 1)`;
    return;
  }
  wakeLiquidEffortThumb();
}

(function bindLiquidEffortSliderInteractions() {
  const track = document.getElementById('msEffortTrack');
  if (!track) return;

  if (typeof ResizeObserver === 'function') {
    new ResizeObserver(() => {
      if (!__lgSlider.dragging) syncLiquidEffortThumb({ immediate: true });
    }).observe(track);
  }

  track.addEventListener('pointerdown', (ev) => {
    if (ev.button !== 0) return;
    const enabledPills = Array.from(track.querySelectorAll('button.ms-effort-pill:not(:disabled)'));
    if (!enabledPills.length) return;
    const clickedPill = ev.target.closest('button.ms-effort-pill');
    if (clickedPill && clickedPill.disabled) return;

    const startClientX = ev.clientX;
    const startClientY = ev.clientY;
    let moved = false;

    const updateDragAt = (clientX, clientY) => {
      const tr = track.getBoundingClientRect();
      const scaleX = track.offsetWidth > 0 ? tr.width / track.offsetWidth : 1;
      const scaleY = track.offsetHeight > 0 ? tr.height / track.offsetHeight : 1;
      const relX = (clientX - tr.left) / (scaleX || 1);
      const relY = (clientY - tr.top) / (scaleY || 1);

      // 1. 先按指针 Y 坐标锁定最近的可用行（兼容窄屏 <= 680px 侧边栏 2x2 双行网格，防止滑入右侧禁用格时跨行跳回上一行）
      let bestRowTop = enabledPills[0].offsetTop;
      let minRowDistY = Infinity;
      for (const p of enabledPills) {
        const cy = p.offsetTop + p.offsetHeight * 0.5;
        const dy = Math.abs(relY - cy);
        if (dy < minRowDistY) {
          minRowDistY = dy;
          bestRowTop = p.offsetTop;
        }
      }
      const rowPills = enabledPills.filter((p) => Math.abs(p.offsetTop - bestRowTop) <= 10);
      const candidates = rowPills.length > 0 ? rowPills : enabledPills;

      // 2. 在当前行可用档位内匹配水平最近项，并按当前行的可用区间施加 0.2x 橡皮筋越界阻尼
      let nearest = candidates[0];
      let minDistX = Infinity;
      let rowMinLeft = Infinity;
      let rowMaxRight = -Infinity;
      for (const p of candidates) {
        const cx = p.offsetLeft + p.offsetWidth * 0.5;
        const dx = Math.abs(relX - cx);
        if (dx < minDistX) {
          minDistX = dx;
          nearest = p;
        }
        if (p.offsetLeft < rowMinLeft) rowMinLeft = p.offsetLeft;
        if (p.offsetLeft + p.offsetWidth > rowMaxRight) rowMaxRight = p.offsetLeft + p.offsetWidth;
      }

      const targetW = nearest.offsetWidth;
      const targetH = nearest.offsetHeight;
      const rawLeft = relX - targetW * 0.5;
      const maxAllowedLeft = Math.max(rowMinLeft, rowMaxRight - targetW);
      let clampedLeft = rawLeft;
      if (rawLeft < rowMinLeft) {
        clampedLeft = rowMinLeft - (rowMinLeft - rawLeft) * 0.2;
      } else if (rawLeft > maxAllowedLeft) {
        clampedLeft = maxAllowedLeft + (rawLeft - maxAllowedLeft) * 0.2;
      }
      const nearestCenterY = nearest.offsetTop + targetH * 0.5;
      const dampedTop = nearest.offsetTop + Math.max(-5, Math.min(5, (relY - nearestCenterY) * 0.14));

      __lgSlider.tx = clampedLeft;
      __lgSlider.ty = dampedTop;
      __lgSlider.tw = targetW;
      __lgSlider.th = targetH;
      wakeLiquidEffortThumb();

      const nextId = nearest.dataset.effortId;
      if (nextId && nextId !== msSelectedEffort) {
        msSelectedEffort = nextId;
        track.querySelectorAll('button.ms-effort-pill').forEach((b) => {
          const isSel = b === nearest;
          b.classList.toggle('is-selected', isSel);
          b.setAttribute('aria-checked', String(isSel));
        });
        syncResolvedModelInputs();
      }
    };

    const onMove = (mv) => {
      if (!moved && Math.hypot(mv.clientX - startClientX, mv.clientY - startClientY) > 4) {
        moved = true;
        __lgSlider.dragging = true;
        track.classList.add('is-dragging');
      }
      if (moved) {
        updateDragAt(mv.clientX, mv.clientY);
      }
    };

    const onUp = () => {
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('pointerup', onUp, true);
      window.removeEventListener('pointercancel', onUp, true);
      if (moved) {
        track.__suppressNextClick = true;
        setTimeout(() => { track.__suppressNextClick = false; }, 0);
        __lgSlider.dragging = false;
        track.classList.remove('is-dragging');
        syncLiquidEffortThumb({ immediate: false });
        const prevEl = document.getElementById('msResolvedIdPreview');
        if (prevEl && typeof window.animateSubPanel === 'function') window.animateSubPanel(prevEl);
      }
    };

    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('pointerup', onUp, true);
    window.addEventListener('pointercancel', onUp, true);
  });
})();

// 首帧立即预渲染液态玻璃思考强度滑块轨道，避免等待 CLI 模型列表期间空白
renderModelStudioUI({ reason: 'init' });

// Bind vendor filter tabs once
document.querySelectorAll('#msVendorTabs [data-ms-vendor]').forEach((tabBtn) => {
  tabBtn.addEventListener('click', () => {
    msVendorFilter = tabBtn.dataset.msVendor || 'all';
    document.querySelectorAll('#msVendorTabs [data-ms-vendor]').forEach((b) => {
      b.classList.toggle('active', b === tabBtn);
    });
    renderModelStudioUI();
    if (typeof window.staggerRevealCards === 'function') {
      window.staggerRevealCards(
        document.querySelectorAll('#msModelGrid .ms-model-card, #msEffortTrack'),
        { baseDelay: 0, stepMs: 36, maxDelay: 380 }
      );
    }
  });
});

function populateDshModelSelect(models, currentModel, { stagger = false } = {}) {
  window.__msCatalogLoaded = true;
  msFamilies = buildModelFamilies(models, currentModel);
  const sp = splitModelAndEffort(currentModel, currentModel);
  if (msFamilies.some(f => f.baseId === currentModel)) sp.baseId = currentModel;
  const hasMatchedBase = Boolean(sp.baseId && msFamilies.some((f) => f.baseId === sp.baseId));
  msSelectedBaseId = hasMatchedBase ? sp.baseId : (msFamilies[0]?.baseId || '');
  if (sp.suffixEffort) {
    msSelectedEffort = sp.suffixEffort;
  }
  renderModelStudioUI();
  if ((stagger || !window.__msInitialStaggered) && currentConsolePage === 'models' && typeof window.staggerRevealCards === 'function') {
    window.__msInitialStaggered = true;
    window.staggerRevealCards(
      document.querySelectorAll('#msModelGrid .ms-model-card, #msEffortTrack'),
      { baseDelay: 20, stepMs: 36, maxDelay: 400 }
    );
  }
}

async function refreshDshModel(force = false, opts = {}) {
  const msgEl = document.getElementById('dshEffortMsg');
  try {
    const r = await api('/api/engine/model' + (force ? '?refresh=1' : ''));
    if (!r?.ok) throw new Error(catalogError(r?.error));
    if (force && !r.catalogProbed) throw new Error('后端未返回动态模型库');
    if (r.backend) currentBackend = String(r.backend);
    const isAgy = currentBackend === 'agy-cli';
    if (engineConfig?.backend === 'agy' && r.ok) {
      engineConfig.model = r.model;
      engineConfig.effort = r.reasoningEffort;
      document.getElementById('engineCurrent').textContent = engineSummary(engineConfig);
    }

    msGroupVariants = !!r.catalogProbed;
    const option = engineConfig?.choices.find(item => item.backend === 'agy');
    if (option) option.cached = msGroupVariants;
    document.getElementById('dshModelRefresh').hidden = !!r.readOnly || !option?.canProbe;
    const spActive = splitModelAndEffort(r.model || '');
    const activeEffort = spActive.suffixEffort || String(r.reasoningEffort || 'none');
    const models = Array.isArray(r.models) ? r.models : [];
    msAdvertisedEfforts = (r.options || []).filter(e => e !== 'max');
    const normalizedEff = activeEffort;
    msSelectedEffort = normalizedEff;
    portableModelReadOnly = !!r.readOnly || !models.length;
    document.getElementById('dshEffortSave').disabled = portableModelReadOnly;
    populateDshModelSelect(models, models.length ? r.model : '');
    updateLiveModelChip(r.model || '', normalizedEff);

    const parts = [];
    parts.push(msGroupVariants ? `AGY · ${msFamilies.length} 款模型，${models.length} 个可选组合` : '当前显示启动配置');
    if (!models.some(item => item.id === r.model)) parts.push('当前模型未列出，选择新模型并保存后才会切换');
    parts.push(r.readOnly ? '当前为只读模式' : '保存后从下一回合生效，单独指定模型的会话保留各自配置');
    document.getElementById('dshEffortNote').textContent = parts.join('；') + '。';
    document.getElementById('dshEffortSideEffect').textContent = '';

    if (!opts.keepMsg && msgEl) {
      msgEl.textContent = force ? `✅ 已刷新模型库（${msFamilies.length} 款基座模型）` : '';
      msgEl.className = force ? 'meta ok' : 'meta';
    }
    if (isAgy && currentConsoleGroup === 'sessions' && !document.hidden && typeof ensureLiveStream === 'function') ensureLiveStream();
    return r;
  } catch (error) {
    if (msgEl) {
      msgEl.textContent = '读取失败，已保留原配置。' + (error?.message ?? error);
      msgEl.className = 'meta err';
    }
    return null;
  }
}

