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
    let mut html=src.replace("</head>",r#"<style>[data-portable-off],#memEvalAffBtn,[data-aff-eval-btn],[data-set-owner]{display:none!important}</style></head>"#)
        .replace("定制版 v2.8.0","Rust 独立版")
        .replace("ws://127.0.0.1:3120/onebot/v11/ws","尚未配置反向监听")
        .replace("http://127.0.0.1:3120/api/generic/v1/message","当前不可用")
        .replace("ws://127.0.0.1:3120/generic/v1/ws","当前不可用")
        .replace("按群查看原始消息流","按会话查看原始消息流")
        .replace("静默模式下仅管理员可对话。拉取好友后可直接从下拉框选择（会自动加入私聊白名单），拉取不到时再手动填 QQ 号。","管理员由启动配置指定。只能在授权范围内启停白名单。")
        .replace(r#"id="obOwnerQQ" placeholder="或手动输入 QQ 号""#,r#"id="obOwnerQQ" readonly placeholder="未指定或不可见""#)
        .replace("阻尼防崩与 LLM 动态评估参数设置","全局好感度与阻尼设置")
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
    section(
        &mut html,
        "<details class=\"settings-group\" hidden><summary>语音库与语音发送",
        "<button id=\"voiceRefreshBtn\"",
        r#"
      <details class="settings-group"><summary>语音库与发送校验</summary><div class="settings-content">
      <div class="meta">使用独立运行时的 audio/ 语音库。默认仅校验，发送还需要目标授权和可用网关。</div>
      <div class="row" style="flex-wrap:wrap;gap:8px;align-items:center">
        "#,
    );
    section(
        &mut html,
        "        上限：时长 <code>maxSeconds</code>",
        "      </div></details>",
        "      </div>\n",
    );
    html = html
        .replace(r#"id="voiceSendDryRun""#, r#"id="voiceSendDryRun" checked"#)
        .replace("试发选中语音", "校验选中语音")
        .replace(
            "qq_send_voice / qq_list_voices",
            "qq_speak / qq_send_voice / qq_list_voices",
        )
        .replace(
            "发送语音条（只能发语音库里的音频；偶然而为的强表达）",
            "合成语音或使用语音库发送语音条",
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
  '#section-companion-state','#simPromptDetails','#obOwnerPickerWrap','#clearWsBtn',
  '#section-generic-channel','#section-security','#section-token','#obCheckMcp',
  '.ob-import-hero','#obManualPresetDetails','#openExternalBrowser','#refreshConsole',
  '#slangBatchResearch','#slangModalSendResearch','#slangResearch','#slangQuickSwitches',
  '#semAuxSaveBtn','#semAuxTestBtn','#semAuxOpenaiFields','#semAuxEmbedRemoteFields',
  '[data-route="social-v1"]','[data-route="stickers"]'
].join(',')).forEach(hidePortable);
for (const id of ['affCfgLlmEval','affCfgAutoBg']){
  hidePortable(document.getElementById(id)?.closest('label'));
}
hidePortable(document.getElementById('section-v2-trpg')?.closest('details.console-fold'));
hidePortable(document.getElementById('obAccessToken')?.parentElement.parentElement);
hidePortable(document.getElementById('semAuxEnabled')?.closest('label'));
hidePortable(document.getElementById('slangModalSources')?.previousElementSibling);
hidePortable(document.getElementById('slangModalSources'));
for(const id of ['v2StickerCollectEnabled','v2StickerCollectRemarkMax','v2StickerPromptMax','obClearToken','slangThresholds','slangLearnerPreset','slangWorkspaceTitle','slangAutoResearch','semAuxSilenceLlm','semAuxBackend']){
  hidePortable(document.getElementById(id)?.closest('div.row'));
}
hidePortable(document.getElementById('permLimitAts')?.parentElement);
const portableTools=[
  ['getAudio','qq_get_message_audio','读取当前会话可见的语音消息'],
  ['getVideo','qq_get_message_video','抽取当前会话可见的视频预览帧'],
  ['searchHistory','qq_search_history','检索已授权的会话历史'],
  ['sendSelfImage','qq_send_self_image','发送角色形象图'],
  ['sendGeneratedImage','qq_send_generated_image','发送本会话隔离目录内的生成图'],
  ['codexGenerateImage','qq_codex_generate_image','按要求生成或编辑图片并发送'],
  ['webSearch','web_search','按启动授权搜索资料'],
  ['webFetch','web_fetch','按启动授权提取网页正文']
];
for(const [key,name,description] of portableTools){
  const el=document.querySelector('#v2Tools label.v2-tool-item')?.cloneNode(true);
  if(!el)continue;
  el.querySelector('input').dataset.v2Tool=key;
  el.querySelector('b').textContent=name;
  el.querySelector('.meta').textContent=description;
  document.getElementById('v2Tools').append(el);
}
for(const input of document.querySelectorAll('[data-v2-tool]')){
  if(['sendBurst','collectSticker','stickerNote','setStickerRemark','trpgDice'].includes(input.dataset.v2Tool)){
    hidePortable(input.closest('label'));
    input.removeAttribute('data-v2-tool');
  }
}
let portableGroupKeys=[],portableScopes=[],portableGranted=new Set(),portableWlReadOnly=true;
function canEditTarget(key){
  return !portableWlReadOnly && portableGranted.has(key) && key!=='private:'+wlSavedState.ownerQQ;
}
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
    el.replaceChildren(new Option(id==='affGroupFilter'?'全部授权会话':'选择会话',''),...scopes.map(k=>new Option(k,k)));
    if(scopes.includes(old))el.value=old;
    else if(old)el.dispatchEvent(new Event('change'));
  }
  if (memUiState.topTab==='groups') void loadMemGroupTab();
}
"#;

fn onboarding(s: &mut String) {
    section(
        s,
        "    if (lastKnownStatus && lastKnownStatus.mode !== 'reserved2'",
        "    const ecoHintText =",
        "",
    );
    section(
        s,
        "      const actionSummary = chosen.enableSlang",
        "      const syncHint = r.forceSyncedCount",
        r#"
      const actionSummary=slangFailed?'社交配置已保存，黑话配置更新失败':'已按启动授权应用设置';
"#,
    );
    *s=s.replace("const r = await api('/api/socialV2/config', 'POST', payload);",r#"
    const r=await api('/api/socialV2/config','POST',payload);
    let slangFailed=false;
    if(r?.ok && (chosen.enableSlang||chosen.disableSlang)){
      try {
        const sr=await api('/api/slang/config','POST',chosen.enableSlang?{enabled:true,autoExtract:true}:{autoExtract:false});
        slangFailed=!sr?.ok;
      } catch {slangFailed=true;}
    }"#)
      .replace("else if (k === 'sendVoice')","else if (k==='sendVoice' || portableTools.some(([key])=>key===k))")
      .replace("includeInPrompt: true,", "includeInPrompt: false,")
      .replace("let obBridgePort = 3120;","let obBridgePort = 0, savedReverseUrl = '';")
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
    *s=s.replace("    const r = await api('/api/roles');","    const r = await api('/api/roles'); if(!r?.ok){setRoleMsg(r?.error||'读取人格列表失败',false);return;}")
        .replace("void refreshCompanionState({ fillForm: !compFormLoaded });","")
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
    permissions(s);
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
        .replace("qs.set('groupId', memUiState.affGroupId)","qs.set('key', memUiState.affGroupId)")
        .replace("llmEvalEnabled: Boolean(document.getElementById('affCfgLlmEval')?.checked),","")
        .replace("autoBackgroundEval: Boolean(document.getElementById('affCfgAutoBg')?.checked),","")
        .replace("六级好感度与阻尼防崩参数已保存并热生效');","好感度与阻尼参数已保存'); memAffConfigLoaded=false;")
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
    match name {
        "core" => {
            s.insert_str(0, MOUNT);
            s=s.replace("const s = await api('/api/status');","const s = await api('/api/status'); if(!s?.ok)throw new Error(s?.error||'状态读取失败');");
            s = s.replace(
                "window.localStorage.",
                "(k==='consoleToken'?window.sessionStorage:window.localStorage).",
            );
            section(
                &mut s,
                "  if (res.status === 401) {",
                "  const textBody = await res.text();",
                r#"
  if (res.status === 401) {
    safeStorageRemove('consoleToken');
    throw new Error('控制台授权失效，请重新打开本副本的控制台地址');
  }
"#,
            );
            section(
                &mut s,
                "    // 若客户端 Sidecar Gateway",
                "  if (res.status === 401)",
                "    throw netErr;\n  }\n",
            );
        }
        "onboarding" => onboarding(&mut s),
        "memory" => memory(&mut s),
        "slang-security" => slang(&mut s),
        "persona" => persona(&mut s),
        "social-v2" => {
            social(&mut s);
            if let Some(i) = s.find("function fillTrpgConfigForm(") {
                s.truncate(i)
            }
            s=s.replace("if (pageEl) pageEl.checked = on;", "if (pageEl && !document.getElementById('rustSlangScope')?.value) pageEl.checked = on;");
            s = s
                .lines()
                .filter(|line| {
                    ![
                        "slangResearch",
                        "factCheck",
                        "trpgDice",
                        "stickerPrompt",
                        "stickerCollect",
                    ]
                    .iter()
                    .any(|id| line.trim().starts_with(&format!("{{ id: '{id}',")))
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        "router" => {
            section(
                &mut s,
                "    connection.textContent = ready ? '推理引擎已连接'",
                "  if (typeof syncLiveInjectWhitelist",
                r#"
    const connected=status.dshConnected===true;
    const label=connected?'已连接':ready?'已配置，待连接':'未配置';
    connection.textContent='推理引擎'+label;
    connection.className='status-badge '+(connected?'online':'offline');
    metricDsh.textContent=label;
    metricDsh.className=connected?'ok':'';
    metricDshHint.textContent=ready?'按启动配置调用受信进程':'启动时未指定推理进程';
  }
"#,
            );
            s=s.replace("const engVal = engineReady ?", "const engVal = !isAgy && engineReady && !status.dshConnected?'待连接':engineReady ?")
                .replace("const engState = engineReady ?", "const engState = !isAgy && engineReady && !status.dshConnected?'warn':engineReady ?")
                .replace("refreshPending(), refreshSocialStatus(), refreshV2Activity()", "refreshPending(), refreshV2Activity()");
            s=s.replace("if (typeof loadGenericChannelConfig === 'function') void loadGenericChannelConfig();","")
                .replace("void refreshExtensionsPanel();","")
                .replace("if (fold) page = fold.dataset.route;","if(fold?.closest('[data-portable-off]')) return; if (fold) page = fold.dataset.route;")
                .replace("if (page === 'onboarding' &&", "if ((page === 'onboarding' || page === 'models') &&")
                .replace("未检测到 agy CLI，推荐在「机器人接入」页切换为客户端内置引擎","请检查启动配置中的受信 CLI")
                .replace("for (const entry of featureIndex) {","for(let i=featureIndex.length-1;i>=0;i--){if(featureIndex[i].target.closest('[data-portable-off]'))featureIndex.splice(i,1)}\nfor (const entry of featureIndex) {");
        }
        "sessions" => sessions(&mut s),
        "updater-shared" => whitelist(&mut s),
        "models" => models(&mut s),
        // Common startup and theme wiring lives after the Bilibili handlers.
        "bilibili" => {
            if let Some(i) = s.find("refresh(); refreshRoles();") {
                s = s[i..]
                    .replace("refreshPresets(); loadSocialForm();", "")
                    .replace("refreshSocialStatus();", "")
                    .replace("loadSecurity();", "")
                    .replace("refreshSimPrompt();", "");
            }
        }
        "douyin" => return "",
        _ => return src,
    }
    s.leak()
}

fn whitelist(s: &mut String) {
    section(
        s,
        "  const ownerRaw = String(document.getElementById('obOwnerQQ')",
        "  try {\n    const r = await api('/api/whitelist'",
        r#"
  const payload={allow:{
    groups:splitIds(document.getElementById('obAllowGroups').value),
    private:splitIds(document.getElementById('obAllowPrivate').value)
  }};
"#,
    );
    section(
        s,
        "      applySavedWhitelistSnapshot({",
        "      syncWlSaveBar();",
        "      applySavedWhitelistSnapshot(r);\n",
    );
    *s=s.replace("const pArr = (w.allow?.private",r#"
  if(!w.ok || !Array.isArray(w.allow?.groups) || !Array.isArray(w.allow?.private))return;
  syncPortableGroups(gArr,w.allow.private);
  portableGranted=new Set([...portableScopes,
    ...(w.deny?.groups||[]).map(id=>'group:'+id),
    ...(w.deny?.private||[]).map(id=>'private:'+id)]);
  portableWlReadOnly=!!w.readOnly;
  for(const id of ['obAllowGroups','obAllowPrivate','wlSaveBtn','obSaveWhitelistBtn']){
    const el=document.getElementById(id);
    if(el)el.disabled=portableWlReadOnly;
  }
  const pArr = (w.allow?.private"#)
        .replace("async function saveWhitelistChanges() {","async function saveWhitelistChanges() { if(portableWlReadOnly)return showConsoleToast('白名单只读');")
        .replace("白名单与管理员已保存","白名单已保存")
        .replace("if (saveBtn) saveBtn.disabled = false;","if (saveBtn) saveBtn.disabled = portableWlReadOnly;")
        .replace("if (legacyBtn) legacyBtn.disabled = false;","if (legacyBtn) legacyBtn.disabled = portableWlReadOnly;")
        .replace("refreshPending(), refreshSocialStatus(), refreshSlang()","refreshPending(), refreshSlang()");
}

fn sessions(s: &mut String) {
    *s=s.replace("await saveMode(b.dataset.mode);","if(b.dataset.mode==='reserved2')showConsoleToast('当前使用发言模式');")
        .replace("r.message || '正在重启…'","r.ok ? (r.message || '已请求重启') : (r.error || '重启请求失败')")
        .replace("  for (const gid of draftGroups) {","  for(const key of portableGranted)ensureRow(key);\n  for (const gid of draftGroups) {")
        .replace(r#"data-wl-toggle-key="${esc(x.key)}""#,r#"data-wl-toggle-key="${esc(x.key)}"${canEditTarget(x.key)?'':' disabled'}"#)
        .replace("function toggleKeyInWhitelistDraft(key, nextChecked) {","function toggleKeyInWhitelistDraft(key, nextChecked) { if(!canEditTarget(key))return;")
        .replace("function syncDrawerWhitelistButton() {\n  const btn = document.getElementById('sdToggleWlBtn');","function syncDrawerWhitelistButton() {\n  const btn = document.getElementById('sdToggleWlBtn'); if(btn)btn.disabled=!canEditTarget(activeSessionDrawerKey);")
        .replace("let voiceLibraryLoaded = false;", r#"
let voiceLibraryLoaded=false;
document.getElementById('voiceSendDryRun').addEventListener('change',function(){
  document.getElementById('voiceSendBtn').textContent=this.checked?'校验选中语音':'试发选中语音';
});"#)
        .replace("  const entry = voiceEntries[Number(pick.value)];",r#"
  const entry=voiceEntries[Number(pick.value)];
  if(!entry || entry.ok===false)return showConsoleToast('请选择可用语音');
  if(!portableScopes.includes(target))return showConsoleToast('请选择白名单会话');
  if(!dryRun && !await uiConfirm('确认向 '+target+' 发送选中语音？'))return;"#)
        .replace("    voiceEntries = Array.isArray(r.voices)", "    if(!r?.ok)throw new Error(r?.error||'语音库不可用');\n    voiceEntries = Array.isArray(r.voices)")
        .replace("if (r.dryRun) {", "if (r.ok && r.dryRun) {")
        .replace("  }\n  const endpoint = editing || exists", "    roleEditorState.name=name;\n  }\n  const endpoint = editing || exists")
        .replace("const modelSel = document.getElementById('dshModelSelect');","if(portableModelReadOnly)return; const modelSel = document.getElementById('dshModelSelect');")
        .replace("this.disabled = false;\n  }\n});\ndocument.getElementById('silentOn')","this.disabled = portableModelReadOnly;\n  }\n});\ndocument.getElementById('silentOn')");
}

fn models(s: &mut String) {
    // Each configured ID is distinct, even when both foo and foo-high exist.
    section(
        s,
        "function getStandaloneSupportedEfforts(fam)",
        "function syncResolvedModelInputs()",
        r#"
function getStandaloneSupportedEfforts(){ return msAdvertisedEfforts; }
let portableModelReadOnly=true;
document.getElementById('dshEffortSave').disabled=true;
"#,
    );
    *s=s.replace("const MS_EFFORT_DEFS = [", "const MS_EFFORT_DEFS = [\n  {id:'none',icon:'◎',title:'跟随模型',desc:'不指定思考强度'},")
        .replace("if (String(item.id || '').trim().toLowerCase() === 'gemini-pro-orchestrator-argon') continue;","")
        .replace("const baseId = m ? m[1] : id;", "const baseId = id;")
        .replace("-(low|medium|high|xhigh|max)$/i);","-(low|medium|high|xhigh|max)$/);")
        .replace("allowed.includes('high') && finalEffort === 'xhigh' ? 'high' : 'medium'","allowed.includes('none')?'none':allowed[0]")
        .replace("def.id !== 'max' || famVarKeys.includes('max')", "activeSupportedKeys.includes(def.id)")
        .replace("    if (r.backend) currentBackend",r#"
    portableModelReadOnly=!r?.ok || !!r.readOnly;
    document.getElementById('dshEffortSave').disabled=portableModelReadOnly;
    if(!r?.ok)throw new Error(r?.error==='model_not_configured'?'启动配置未指定模型':r?.error||'模型库不可用');
    if (r.backend) currentBackend"#)
        .replace("Array.isArray(r.options) && r.options.length ? r.options : ['low', 'medium', 'high', 'xhigh']","(r.options||[]).filter(e=>e!=='max')")
        .replace("(!activeEffort || activeEffort === 'none') ? 'medium' : activeEffort", "activeEffort")
        .replace("已聚合为 ${msFamilies.length} 款独立基座大模型（底层共 ${models.length} 个档位路由）","启动配置授权 ${models.length} 个模型")
        .replace("parts.push('切换后自动写入配置并热更新全部 QQ 会话，互不干扰客户端日常工作区');","parts.push(r.readOnly?'当前为只读模式':'保存后从下一回合生效，单独指定模型的会话保留各自配置');")
        .replace("款基座模型","个模型")
        .replace("AGY 引擎","Rust 独立版").replace("QQ ↔ AGY 独立引擎","独立运行时").replace("AGY 推理引擎","受信推理引擎");
}

fn social(s: &mut String) {
    // A successful write can still be capped by startup permissions.
    s.insert_str(
        0,
        r#"
function portableApplied(changes,effective){
  if(!changes || typeof changes!=='object' || Array.isArray(changes))
    return JSON.stringify(changes)===JSON.stringify(effective);
  return Object.entries(changes).every(([k,v])=>portableApplied(v,effective?.[k]));
}
"#,
    );
    *s=s.replace("    const c = r.config || {};\n    document.getElementById('v2Enabled')",r#"
    if(!r?.ok || !r.config)throw new Error(r?.error||'无法读取社交配置');
    const c=r.config;
    document.getElementById('v2Enabled')"#)
        .replace("v2ConfigLoadedOnce = true;\n  } catch {}",r#"
    v2ConfigLoadedOnce=true;
    return true;
  } catch(error) {
    v2ConfigLoadedOnce=false;
    const msg=document.getElementById('v2ConfigMsg');
    msg.textContent=error?.message||'社交配置不可用';
    msg.className='meta err';
    return false;
  }"#)
        .replace("async function saveV2Config(options = {}) {",r#"
async function saveV2Config(options = {}) {
  if(!v2ConfigLoadedOnce){
    if(await loadV2Config())showConsoleToast('已重新读取配置，请确认后再保存');
    return;
  }"#)
        .replace("    await loadV2Config();\n    if (syncedToCustom)",r#"
    if(!await loadV2Config())return;
    if(!portableApplied(body,{...r.config,maxConcurrentTurns:r.maxConcurrentTurns})){
      msg.textContent='部分设置受启动授权或参数范围限制，已重新显示生效值';
      msg.className='meta';
      v2Dirty.clear();
      syncV2SaveBar();
      showConsoleToast(msg.textContent);
    }
    if (syncedToCustom)"#)
        .replace("  await loadV2Config();\n  syncV2SaveBar();","  if(!await loadV2Config())return;\n  syncV2SaveBar();")
        .replace("    if (f.slang) {\n      v2HubSlangCfg", r#"
    if(!f.slang && !portableApplied(f.body(on),f.id==='voiceTts'?{voice:{tts:r.config}}:r.config))
      throw new Error('当前启动授权未允许该设置');
    if (f.slang) {
      v2HubSlangCfg"#)
        .replace("    const el = document.getElementById('v2ActivityStatus');", r#"
    const el = document.getElementById('v2ActivityStatus');
    if(!r?.ok){el.textContent=r?.error||'状态未知';el.className='v2-run-pill err';return;}"#)
        .replace("await api('/api/socialV2/activity', 'POST', { paused: true });", "const result=await api('/api/socialV2/activity','POST',{paused:true}); if(!result?.ok)showConsoleToast(result?.error||'暂停失败');")
        .replace("await api('/api/socialV2/activity', 'POST', { paused: false });", "const result=await api('/api/socialV2/activity','POST',{paused:false}); if(!result?.ok)showConsoleToast(result?.error||'恢复失败');")
        .replace("if (r?.ok && r.config) fillTtsConfigForm(r.config);",r#"
    if(r?.ok && r.config){
      fillTtsConfigForm(r.config);
      renderV2FeatureHub();
    } else {
      document.getElementById('v2TtsMsg').textContent=r?.error||'语音配置不可用';
    }"#)
        .replace("语音合成设置已保存并热生效","语音合成设置已保存，实际合成受启动授权限制");
}

fn permissions(s: &mut String) {
    // The response is the effective policy. Don't write inherited denials
    // back as new group-specific vetoes when editing an unrelated field.
    *s=s.replace("  ['sendImage', '发图 / 生图'],","  ['sendImage','发图 / 生图'], ['sendVoice','发送语音'],")
        .replace("    case 'sendSticker':", "    case 'sendVoice':return tools?.sendVoice===false;\n    case 'sendSticker':")
        .replace("let botPermCache = null;", r#"
let botPermCache=null;
const permTarget=document.getElementById('permGroupOverrideId');
const permGroupFields={sendImage:'permGroupSendImage',sendPoke:'permGroupSendPoke',atAll:'permGroupAtAll'};
function syncPermGroup(){
  const policy=botPermCache?.groups?.[permTarget.value.trim()];
  for(const [key,id] of Object.entries(permGroupFields)){
    const el=document.getElementById(id);
    el.disabled=!policy;
    el.checked=policy?.[key]===true;
  }
}
permTarget.addEventListener('input',syncPermGroup);
document.getElementById('permSaveBtn').disabled=true;
"#)
        .replace("    botPermCache = r.config;", r#"
    botPermCache=r.config;
    document.getElementById('permSaveBtn').disabled=!!r.readOnly;
    syncPermGroup();"#)
        .replace("    globalPatch[act] = el.checked;",r#"
    if(el.checked===(botPermCache.global[act]!==false && botPermCache.roles.autonomous[act]!==false))return;
    globalPatch[act] = el.checked;"#);
    section(
        s,
        "  const gid = document.getElementById('permGroupOverrideId')",
        "  if (r && r.ok) {",
        r#"
  const gid=permTarget.value.trim();
  const groups={};
  if(gid){
    if(!/^[1-9]\d*$/.test(gid) || !botPermCache.groups?.[gid])return showConsoleToast('请输入已授权并启用的群号');
    const patch={};
    for(const [key,id] of Object.entries(permGroupFields)){
      const next=document.getElementById(id).checked;
      if(next!==botPermCache.groups[gid][key])patch[key]=next;
    }
    if(Object.keys(patch).length)groups[gid]=patch;
  }
  const limits={};
  for(const [key,id] of [['maxImagesPerTurn','permLimitImages'],['pokeCooldownSec','permLimitPokeSec']]){
    const el=document.getElementById(id);
    if(!el.value || !el.reportValidity())return showConsoleToast('请检查限频参数');
    if(el.valueAsNumber!==botPermCache.limits[key])limits[key]=el.valueAsNumber;
  }
  const changes={global:globalPatch,roles:{autonomous:autoPatch},groups,limits};
  const r=await api('/api/permissions','POST',changes);
  if(r?.ok && !portableApplied(changes,r.config)){
    msgEl.textContent='部分权限受上级配置限制，已显示生效值';
    msgEl.className='meta';
    showConsoleToast(msgEl.textContent);
    await loadBotPermissions();
    return;
  }
"#,
    );
    *s = s.replace(
        "gid ? `✅ 已保存全局矩阵并覆写群 ${gid}`",
        "groups[gid] ? `✅ 已更新群 ${gid} 的权限`",
    );
}
