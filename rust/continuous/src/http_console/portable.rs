//! Adapt only the embedded console. The Node app and the shared DOM IDs
//! stay intact. Resource initialization runs once for both HTTP and MCP.
fn section(s: &mut String, from: &str, to: &str, replacement: &str) {
    if let Some(begin) = s.find(from) {
        if let Some(end) = s[begin..].find(to) {
            s.replace_range(begin..begin + end, replacement)
        }
    }
}
pub(super) fn page(src: &'static str) -> &'static str {
    let mut html=src.replace("</head>",r#"<style>[data-portable-off],#memEvalAffBtn,[data-aff-eval-btn]{display:none!important}</style></head>"#)
        .replace("定制版 v2.8.0","Rust 独立版")
        .replace("ws://127.0.0.1:3120/onebot/v11/ws","尚未配置反向监听")
        .replace("http://127.0.0.1:3120/api/generic/v1/message","当前不可用")
        .replace("ws://127.0.0.1:3120/generic/v1/ws","当前不可用")
        .replace("按群查看原始消息流","按会话查看原始消息流")
        .replace("按群筛选好感度","按会话筛选好感度")
        .replace("声音与作息","语音设置").replace("语音、心情、生活日程","语音库与合成")
        .replace("由 LLM 结合上下文动态加减，","")
        .replace("零外网 Embedding 依赖；每天凌晨 03:30 自动合并重复事实、清理陈旧噪声、提炼兴趣标签并裁剪超窗事件。","按授权会话查看记录，可手动执行本地整理。")
        .replace("保存后热重连，无需重启客户端","无进行中的回合时可切换")
        .replace("通过标准 <b>OneBot v11 协议</b> 连接你自己运行的机器人客户端（NapCat / LLOneBot / SnowLuma / OpenQQ / Lagrange）。","仅开放本机回环。反向监听保存后分配端口，正向地址和鉴权由启动配置指定。测试只探测已保存的连接。")
        .replace("保存并立即重连","保存连接设置")
        .replace("断开当前连接并清空保存的框架、地址与 Token","断开连接并清除保存的端点，保留启动授权")
        .replace("清空之前保存的框架、端口与 Access Token","清除保存的端点")
        .replace("动作权限、限频、令牌","动作权限与限频")
        .replace("体检、测试、桥接、扩展","体检、测试与桥接")
        .replace("由守护窗口启动时，重启后 5 秒自动恢复；清空工作区会归档全部 QQ 会话并清空活动日志。","仅托管运行时可重启。重启后请重新取得本副本的控制台地址。")
        .replace("AI 推理引擎（客户端内置引擎 / agy CLI 切换）","受信 CLI 调用方式")
        .replace("⚡ 自动（优先使用客户端内置引擎 · 免装 CLI）","常驻流式进程")
        .replace("⌨️ 仅用独立 agy CLI 命令行引擎（关掉客户端也可后台运行）","每回合独立进程")
        .replace("检测并保存引擎设置","保存调用方式")
        .replace("agy CLI 可执行路径（可选）","启动时指定的可执行文件")
        .replace("留空自动探测本机 agy / agy.exe","未配置")
        .replace("支持纯客户端内置引擎或独立 agy CLI。","仅使用启动时授权的 CLI。")
        .replace("id=\"obAgyBinInput\"","id=\"obAgyBinInput\" readonly")
        .replace("id=\"obWsUrl\"","id=\"obWsUrl\" readonly")
        .replace("id=\"obHttpUrl\"","id=\"obHttpUrl\" readonly")
        .replace("ws://127.0.0.1:3001","未授权正向 WS")
        .replace("http://127.0.0.1:3000","未授权 HTTP")
        .replace("、B站私信","").replace("与主人 B站私信","")
        .replace("🌐 全局记忆 (global)","选择白名单群")
        .replace("id=\"memV2FactScope\" value=\"global\"","id=\"memV2FactScope\" readonly")
        .replace("后台自动提取黑话（开启后会定时开后台学习会话，桌面端会弹完成通知）","按群从历史消息自动提取候选")
        .replace("语义增强（可选）","本地向量索引")
        .replace("可按需开启「沉默判官灰区模型二审」「夜间 Sleep LLM 语义归纳」与「向量 Embedding 第三召回通道」，任意异常自动无感回退纯规则。","只统计已授权会话的本地索引。");
    section(
        &mut html,
        "<option value=\"client-ls\">",
        "<option value=\"agy-cli\">",
        "",
    );
    section(
        &mut html,
        "<div class=\"meta\">AGY 会从群聊中自动提取",
        "<div class=\"slang-quick",
        r#"<div class="row"><label for="rustSlangScope">词库范围</label><select id="rustSlangScope"><option value="">全局词库</option></select><span class="meta">选定群后可从本群历史提取并审核候选。</span></div>"#,
    );
    html.leak()
}

const MOUNT: &str = r#"
function hidePortable(el) {
  if (!el) return;
  el.setAttribute('data-portable-off','');
  el.hidden = true;
  el.inert = true;
}
document.querySelectorAll([
  '#optionalChannels','#section-extensions','#section-onboarding-launcher',
  '#section-companion-state','#affConfigDetails','#clearWsBtn',
  '#section-generic-channel','#section-security','#section-token','#obCheckMcp',
  '.ob-import-hero','#obManualPresetDetails','#openExternalBrowser','#refreshConsole',
  '#slangBatchResearch','#slangModalSendResearch','#slangResearch','#slangQuickSwitches',
  '#semAuxSaveBtn','#semAuxTestBtn','#semAuxOpenaiFields','#semAuxEmbedRemoteFields',
  '[data-route="social-v1"]','[data-route="stickers"]'
].join(',')).forEach(hidePortable);
hidePortable(document.getElementById('section-v2-trpg')?.closest('details.console-fold'));
hidePortable(document.getElementById('obAccessToken')?.parentElement.parentElement);
hidePortable(document.getElementById('semAuxEnabled')?.closest('label'));
hidePortable(document.getElementById('slangModalSources')?.previousElementSibling);
hidePortable(document.getElementById('slangModalSources'));
for(const id of ['obClearToken','slangThresholds','slangLearnerPreset','slangWorkspaceTitle','slangAutoResearch','semAuxSilenceLlm','semAuxBackend']){
  hidePortable(document.getElementById(id)?.closest('div.row'));
}
let portableGroupKeys=[],portableScopes=[];
function syncPortableGroups(raw,privateIds) {
  const valid=(ids,prefix)=>[...new Set(ids.map(String).filter(x=>/^[1-9]\d*$/.test(x)).map(x=>prefix+x))];
  const keys=valid(raw,'group:');
  const scopes=[...keys,...valid(privateIds,'private:')];
  if(scopes.join()===portableScopes.join() && portableScopes.length)return;
  portableGroupKeys=keys; portableScopes=scopes;
  for(const id of ['gsGroupSelect','rustSlangScope']){
    const el=document.getElementById(id), old=el.value;
    el.replaceChildren(new Option(id==='gsGroupSelect'?'选择白名单群':'全局词库',''),
        ...keys.map(k=>new Option('群 '+k.slice(6),k)));
    if(keys.includes(old)) el.value=old;
    else if(old) el.dispatchEvent(new Event('change'));
  }
  for(const id of ['memEventsGroupFilter','affGroupFilter']){
    const el=document.getElementById(id),old=el.value;
    el.replaceChildren(new Option('选择会话',''),...scopes.map(k=>new Option(k,k)));
    if(scopes.includes(old))el.value=old;
    else if(old)el.dispatchEvent(new Event('change'));
  }
  if (memUiState.topTab==='groups') void loadMemGroupTab();
}
"#;

fn onboarding(s: &mut String) {
    *s=s.replace("let obBridgePort = 3120;","let obBridgePort = 0, savedReverseUrl = '';")
      .replace("obBridgePort = Number(r.consolePort) || 3120;",r#"
      obBridgePort=Number(r.consolePort)||0;
      savedReverseUrl=r.reverseWsUrl||'';
      document.querySelectorAll('#obModeTabs [data-ob-mode]').forEach(b=>{
        b.disabled=!!r.readOnly || !r.modes?.includes(b.dataset.obMode);
      });
      for(const id of ['obSaveConnectBtn','obReversePath','obResetConnBtn','obTestConnBtn','obStatusTestBtn']){
        document.getElementById(id).disabled=!!r.readOnly || (!r.configured && ['obResetConnBtn','obTestConnBtn','obStatusTestBtn'].includes(id));
      }"#)
      .replace("document.getElementById('obReverseUrlText').textContent = `ws://127.0.0.1:${obBridgePort}${normPath}`;",r#"
  const valid = savedReverseUrl && savedReverseUrl === 'ws://127.0.0.1:'+obBridgePort+normPath;
  document.getElementById('obReverseUrlText').textContent=valid?savedReverseUrl:'保存反向连接设置后显示监听地址';
  document.getElementById('obCopyReverseBtn').disabled=!valid;"#)
      .replace("titleEl.textContent = connected","titleEl.textContent = !r.configured ? '尚未配置网关' : connected")
      .replace("账号信息读取中","可点击测试连接核对账号")
      .replace("或点击上方「📂 从本机配置文件导入」一键读取正确令牌后再保存。","并核对启动配置。")
      .replace("现在可以重新选择框架或点击上方「📂 读取并自动填入」再保存重连。","仅可重用启动时授权的端点。")
      .replace("清空之前保存的连接方式、端口与 Access Token","清空保存的连接端点（保留启动授权）")
      .replace("点击下方可切换纯客户端模式。","可切换流式或单回合调用。")
      .replace("未检测到运行中的反重力客户端或独立 agy CLI；请保持客户端开启，或点击下方配置 CLI 路径。","请在启动配置中指定受信 CLI。")
      .replace("⚠️ 未检测到 agy CLI（推荐切换为「使用客户端内置引擎 · 免装 CLI」）","未配置受信 CLI，无法切换调用方式")
      .replace("renderAgyEngineBadge(r.agy);","renderAgyEngineBadge(r.agy); document.getElementById('obSaveAgyBinBtn').disabled = !!r.agy.readOnly || !r.agy.binaryExists;")
      .replace("autoResearch: true","autoResearch: false")
      .replace("if (typeof loadGenericChannelConfig === 'function') void loadGenericChannelConfig();","");
    section(
        s,
        "    li.textContent = String(step).replaceAll(",
        "    ol.appendChild(li);",
        "    li.textContent = String(step);\n",
    );
}

// HTTP and desktop MCP support the same GET/POST vocabulary. Keep each
// mutation bound to the scope whose list was rendered, including batch edits.
const SLANG: &str = r#"
const rustSlangScope=document.getElementById('rustSlangScope');
let slangSerial=0;
async function slangApi(path, method='GET', body={}) {
  const key=rustSlangScope.value;
  if(method==='GET') return api(path+(key?'?key='+encodeURIComponent(key):''));
  const match=path.match(/^\/api\/slang\/([^/]+)(?:\/(confirm|reject))?$/);
  if(match && (match[2] || method==='DELETE' || method==='PATCH')){
    body={...body,id:match[1],action:match[2] || (method==='DELETE'?'delete':'edit')};
    path='/api/slang/review';
  }
  if(path==='/api/slang/config'){
    const {enabled,autoExtract,extractMinMessages,extractCooldownMs,injectMax}=body;
    body={enabled,autoExtract,extractMinMessages,extractCooldownMs,injectMax};
  }
  if(path==='/api/slang/extract'&&!key) return {ok:false,error:'请先选择白名单群'};
  delete body.sources;
  return api(path,'POST',key?{...body,key}:body);
}
rustSlangScope.addEventListener('change',()=>{
  slangSelected.clear(); closeSlangModal();
  slangEntriesCache=[]; renderSlangPanel(); setSlangMsg('');
  document.getElementById('slangExtract').disabled=!rustSlangScope.value;
  refreshSlang();loadSlangConfig();
});
document.getElementById('slangExtract').disabled=true;
"#;

fn slang(s: &mut String) {
    *s=s.replace("api('/api/slang","slangApi('/api/slang")
        .replace("await api(path, slangModalMode","await slangApi(path, slangModalMode")
        .replace("const r = await slangApi('/api/slang');",r#"
    const serial=++slangSerial;
    const r=await slangApi('/api/slang');
    if(serial!==slangSerial)return;
    if(!r?.ok){setSlangMsg(r?.error||'词库不可用',false);return;}"#)
        .replace("slangApi('/api/slang').then(r => {","const key=rustSlangScope.value; slangApi('/api/slang').then(r => { if(key!==rustSlangScope.value || !r?.ok)return;")
        .replace("if (typeof v2HubSlangCfg !== 'undefined') v2HubSlangCfg = c;","if (!key && typeof v2HubSlangCfg !== 'undefined') v2HubSlangCfg = c;")
        .replace("你可以直接填写含义/用法并转正，也可以先交由 AI 深度联网考证，考证结果返回后在此处删改再确认。","填写含义和用法，确认后在所选范围生效。")
        .replace("日常心情作息及各群说话画风","各群说话画风")
        .replace("管理连接、模型、权限和可选频道。","管理本机连接、模型与权限。")
        .replace("支持 NapCatQQ、LLOneBot、Lagrange 等任意标准 OneBot v11 协议端，可视化配置连接与推理引擎。","仅可使用本副本授权的回环端点。")
        .replace("管理允许对话的对象、管理员权限与控制台访问凭证。","管理允许对话的对象与管理员权限。")
        .replace("setSlangMsg(r.ok ? '✅ 已触发提取'", "if (r.ok) refreshSlang(); setSlangMsg(r.ok ? '已完成本群候选提取'");
    s.push_str(SLANG);
    s.push_str(
        "\nfor (const k of ['social-v1','bilibili','douyin','stickers']) delete consolePages[k];\n",
    );
}

fn persona(s: &mut String) {
    section(
        s,
        "  const sel = document.getElementById('gsGroupSelect');",
        "  const box = document.getElementById('gsList');",
        "",
    );
    *s=s.replace("void refreshCompanionState({ fillForm: !compFormLoaded });","")
        .replace("const r = await api('/api/group-styles/review', 'POST', { id, action });",r#"
        const key=items.find(item=>String(item.id)===id)?.scope;
        if(!key || key!==gsUiState.scope) return showConsoleToast('请重新选择群聊');
        const r=await api('/api/group-styles/review','POST',{key,id,action});
        if(!r.ok)return showConsoleToast(r.error||'审核失败');"#)
        .replace("gsUiState.scope = ev.target.value || '';","gsUiState.scope = ev.target.value || ''; gsUiState.cfgLoaded=false; document.getElementById('gsList').replaceChildren();")
        .replace("const reqScope = gsUiState.scope;","const reqScope = gsUiState.scope; if(!reqScope){document.getElementById('gsList').textContent='请选择白名单群查看画风。';return;}")
        .replace("if (r?.ok) renderGroupStyles(r);","if (r?.ok) renderGroupStyles(r); else document.getElementById('gsList').textContent=r?.error||'画风列表不可用';")
        .replace("const r = await api('/api/group-styles/config', 'POST', { enabled });",r#"
    if(!gsUiState.scope)return showConsoleToast('请先选择白名单群');
    const r=await api('/api/group-styles/config','POST',{key:gsUiState.scope,enabled});
    if(!r.ok)return showConsoleToast(r.error||'设置未保存');"#)
        .replace("q.set('scope', reqScope)","q.set('key', reqScope)")
        .replace("'/api/group-styles/learn', 'POST', { scope }","'/api/group-styles/learn', 'POST', { key:scope }")
        .replace("'/api/group-styles/add', 'POST', { scope,","'/api/group-styles/add', 'POST', { key:scope,");
}

fn memory(s: &mut String) {
    // The sync call reports only the batch it visited. Fetch current totals
    // again rather than present a partial count as the entire whitelist.
    section(
        s,
        "async function loadSemanticAuxPanel()",
        "document.getElementById('semAuxSyncEmbedBtn')",
        r#"
async function loadSemanticAuxPanel(){
  const msg=document.getElementById('semAuxStatusMsg');
  try {
    const r=await api('/api/semantic-aux');
    if(r?.ok) return renderSemanticAuxStatus(r);
    if(msg)msg.textContent=r?.error||'本地索引统计不可用';
  } catch {if(msg)msg.textContent='本地索引统计读取失败';}
}
"#,
    );
    section(
        s,
        "  const eSel = document.getElementById('memEventsGroupFilter');",
        "async function refreshSqliteMemoryOverview()",
        "}\n\n",
    );
    section(
        s,
        "    // 同步群下拉框",
        "    // 仅首次或显式刷新时填充阻尼参数表单",
        "",
    );
    section(
        s,
        "  const scopeSet = new Set(['global']);",
        "  if (!scopes.includes(memUiState.selectedGroupScope))",
        "  const scopes=portableGroupKeys;\n",
    );
    *s=s.replace("if (reqGroup) qs.set('groupId', reqGroup);","if(!reqGroup){listEl.textContent='请选择要查看的会话';return;} qs.set('key',reqGroup);")
        .replace("if (memUiState.affGroupId) qs.set('groupId', memUiState.affGroupId);",r#"
    if(!memUiState.affGroupId){
      wrap.textContent='请选择要查看的会话';
      document.getElementById('affRecentLogsList').replaceChildren();
      document.getElementById('affStageBar').replaceChildren();
      return;
    }
    qs.set('key',memUiState.affGroupId);"#)
        .replace("if (seq !== memAffReqSeq || !r?.ok) return;","if(seq!==memAffReqSeq)return; if(!r?.ok){wrap.textContent=r?.error||'读取失败';document.getElementById('affRecentLogsList').replaceChildren();return;}")
        .replace("groupId: p.groupId, userId: p.userId","key: memScopeKey(p), userId: p.userId")
        .replace("groupId: prof.groupId,", "key: scopeKey,")
        .replace("groupId: gid,", "key: gid==='private'?'private:'+uid:'group:'+gid,")
        .replace("scope: scopeKey,", "key: scopeKey,")
        .replace("scope: memScopeKey(p),","key: memScopeKey(p),")
        .replace("await api('/api/memory-v2/relation-delete', 'POST', { id: Number(btn.dataset.relDel) });",r#"
        const result=await api('/api/memory-v2/relation-delete','POST',{key:scopeKey,id:Number(btn.dataset.relDel)});
        if(!result?.ok)return showConsoleToast(result?.error||'关系未删除');"#)
        .replace("const items = Array.isArray(r?.conflicts)","if(!r?.ok){listEl.textContent=r?.error||'冲突队列不可用';return;} const items = Array.isArray(r?.conflicts)")
        .replace("id: Number(btn.dataset.confId),","key: items.find(c=>String(c.id)===btn.dataset.confId)?.scope, id: Number(btn.dataset.confId),")
        .replace("if (res?.ok) {\n          showConsoleToast('✅ 已完成冲突裁决');","if(!res?.ok)return showConsoleToast(res?.error||'裁决未保存'); if (res?.ok) {\n          showConsoleToast('✅ 已完成冲突裁决');")
        .replace(r#"class="mem-fact-item""#,r#"class="mem-fact-item" data-fact-scope="${esc(f.scope||'')}""#)
        .replace("id: fid,","key:btn.closest('[data-fact-scope]')?.dataset.factScope, id:fid,")
        .replace("memUiState.selectedGroupScope = 'global';","memUiState.selectedGroupScope=scopes[0]||'';")
        .replace("const seq = ++memUiState.groupReqSeq;",r#"
  const seq=++memUiState.groupReqSeq;
  memUiState.groupDetail=null;
  for(const id of ['memV2FactList','memGroupArchivedList']) document.getElementById(id)?.replaceChildren();
  document.getElementById('memGroupSummaryInput').value='';
  document.getElementById('memV2FactScope').value=targetScope;
  for(const id of ['memV2AddFactBtn','memSaveGroupSumBtn'])document.getElementById(id).disabled=!targetScope;
  if(!targetScope){document.getElementById('memGroupTitleLabel').textContent='暂无可管理的白名单群';return;}"#)
        .replace("      renderSemanticAuxStatus(r);","      await loadSemanticAuxPanel();")
        .replace("尚未运行过夜间整理（默认凌晨 03:30 自动整理）","暂无整理记录，可手动整理")
        .replace("memUiState.groupId ? rawProfs : mergeProfilesByUser(rawProfs)","rawProfs")
        .replace("mergeProfilesByUser(rawList).length","rawList.length")
        .replace("const rows = Array.isArray(r?.events)","if(!r?.ok){listEl.textContent=r?.error||'请选择会话';return;} const rows = Array.isArray(r?.events)");
    for (op, field) in [
        ("archive", "factArchive"),
        ("restore", "factRestore"),
        ("delete", "memDelFact"),
    ] {
        let before = format!(
            "await api('/api/memory-v2/fact-{op}', 'POST', {{ id: Number(btn.dataset.{field}) }});"
        );
        let after=format!("const result=await api('/api/memory-v2/fact-{op}', 'POST', {{ key:btn.closest('[data-fact-scope]')?.dataset.factScope,id:Number(btn.dataset.{field}) }}); if(!result?.ok)return showConsoleToast(result?.error||'条目未修改');");
        *s = s.replace(&before, &after);
    }
}

pub(super) fn script(name: &str, src: &'static str) -> &'static str {
    let mut s = src.to_owned();
    match name{
        "core"=>{s.insert_str(0,MOUNT); section(&mut s,"    // 若客户端 Sidecar Gateway","  if (res.status === 401)","    throw netErr;\n  }\n");}
        "onboarding"=>onboarding(&mut s),
        "memory"=>memory(&mut s),
        "slang-security"=>slang(&mut s),
        "persona"=>persona(&mut s),
        "social-v2"=>{
            if let Some(i)=s.find("function fillTrpgConfigForm("){s.truncate(i)}
            s=s.replace("if (pageEl) pageEl.checked = on;", "if (pageEl && !document.getElementById('rustSlangScope')?.value) pageEl.checked = on;");
            s=s.lines().filter(|line|!["slangResearch","factCheck","trpgDice"].iter().any(|id|line.trim().starts_with(&format!("{{ id: '{id}',")))).collect::<Vec<_>>().join("\n");
        }
        "router"=>{
            s=s.replace("if (typeof loadGenericChannelConfig === 'function') void loadGenericChannelConfig();","")
                .replace("void refreshExtensionsPanel();","")
                .replace("if (fold) page = fold.dataset.route;","if(fold?.closest('[data-portable-off]')) return; if (fold) page = fold.dataset.route;")
                .replace("if (page === 'onboarding' &&", "if ((page === 'onboarding' || page === 'models') &&")
                .replace("未检测到 agy CLI，推荐在「机器人接入」页切换为客户端内置引擎","请检查启动配置中的受信 CLI")
                .replace("for (const entry of featureIndex) {","for(let i=featureIndex.length-1;i>=0;i--){if(featureIndex[i].target.closest('[data-portable-off]'))featureIndex.splice(i,1)}\nfor (const entry of featureIndex) {");
        }
        "sessions"=>s=s.replace("r.message || '正在重启…'","r.ok ? (r.message || '已请求重启') : (r.error || '重启请求失败')"),
        "updater-shared"=>s=s.replace("const pArr = (w.allow?.private", "if(w.ok && Array.isArray(w.allow?.groups) && Array.isArray(w.allow?.private))syncPortableGroups(gArr,w.allow.private); const pArr = (w.allow?.private")
            .replace("refreshPending(), refreshSocialStatus(), refreshSlang()","refreshPending(), refreshSlang()"),
        // Common startup and theme wiring lives after the Bilibili handlers.
        "bilibili"=>{if let Some(i)=s.find("refresh(); refreshRoles();"){s=s[i..].replace("refreshPresets(); loadSocialForm();","").replace("refreshSocialStatus();","").replace("loadSecurity();","");}}
        "douyin"=>return "",
        _=>return src,
    }
    s.leak()
}
