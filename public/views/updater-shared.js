function upgradeLgGlassSliders(root = document) {
  const inputs = root.querySelectorAll('input[type="range"].lg-slider');
  inputs.forEach((input) => {
    if (input.parentElement?.classList?.contains('lg-lens-slider')) {
      setLgSliderPct(input);
      return;
    }
    const wrap = document.createElement('div');
    wrap.className = 'lg-lens-slider';
    const track = document.createElement('div');
    track.className = 'lg-lens-track';
    const fill = document.createElement('div');
    fill.className = 'lg-lens-fill';
    track.appendChild(fill);
    const thumb = document.createElement('div');
    thumb.className = 'lg-lens-thumb';
    input.parentNode.insertBefore(wrap, input);
    wrap.append(track, thumb, input);
    setLgSliderPct(input);
  });
}

function setLgSliderPct(el) {
  if (!el) return;
  const min = Number(el.min) || 0;
  const max = Number(el.max) || 100;
  const val = Number(el.value) || 0;
  const pct = max > min ? Math.min(100, Math.max(0, ((val - min) / (max - min)) * 100)) : 0;
  const pctStr = pct.toFixed(2) + '%';
  const ratioStr = (pct / 100).toFixed(4);
  el.style.setProperty('--pct', pctStr);
  el.style.setProperty('--ratio', ratioStr);
  const wrap = el.closest?.('.lg-lens-slider');
  if (wrap) {
    wrap.style.setProperty('--pct', pctStr);
    wrap.style.setProperty('--ratio', ratioStr);
  }
}

// ── Apple Liquid Glass 果冻折射透镜滑块 60fps Hooke 物理引擎（含方向性惯性倾斜）──
(() => {
  const states = new WeakMap();
  const activeSet = new Set();
  let rafId = 0;
  let lastTs = 0;
  const K = 290;
  const D = 14.5;

  function getHost(target) {
    const input = target?.closest?.('input[type="range"].lg-slider');
    if (!input) return null;
    const wrap = input.closest?.('.lg-lens-slider') || input;
    return { input, wrap };
  }

  function getState(wrap, input) {
    let st = states.get(wrap);
    if (!st) {
      st = {
        sx: 1, sy: 1, vx: 0, vy: 0,
        tx: 1, ty: 1,
        skew: 0, vSkew: 0,
        track: 1, vTrack: 0, tTrack: 1,
        hovered: false, active: false,
        lastVal: Number(input?.value) || 0,
      };
      states.set(wrap, st);
    }
    return st;
  }

  function kick(wrap) {
    if (document.documentElement.classList.contains('spring-reduced-motion')) return;
    activeSet.add(wrap);
    if (!rafId) {
      lastTs = performance.now();
      rafId = requestAnimationFrame(step);
    }
  }

  function step(now) {
    const dt = Math.min(0.032, Math.max(0.004, (now - lastTs) / 1000));
    lastTs = now;
    for (const wrap of [...activeSet]) {
      if (!wrap.isConnected) { activeSet.delete(wrap); continue; }
      const st = states.get(wrap);
      if (!st) { activeSet.delete(wrap); continue; }
      const ax = (st.tx - st.sx) * K - st.vx * D;
      const ay = (st.ty - st.sy) * K - st.vy * D;
      const aSkew = (0 - st.skew) * 240 - st.vSkew * 13.5;
      const at = (st.tTrack - st.track) * K - st.vTrack * D;
      st.vx += ax * dt;
      st.vy += ay * dt;
      st.vSkew += aSkew * dt;
      st.vTrack += at * dt;
      st.sx += st.vx * dt;
      st.sy += st.vy * dt;
      st.skew += st.vSkew * dt;
      st.track += st.vTrack * dt;
      wrap.style.setProperty('--thumb-sx', Math.max(0.76, Math.min(1.52, st.sx)).toFixed(4));
      wrap.style.setProperty('--thumb-sy', Math.max(0.72, Math.min(1.42, st.sy)).toFixed(4));
      wrap.style.setProperty('--thumb-skew', Math.max(-18, Math.min(18, st.skew)).toFixed(2) + 'deg');
      wrap.style.setProperty('--track-sy', Math.max(0.92, Math.min(1.36, st.track)).toFixed(4));
      const settled = Math.abs(st.tx - st.sx) < 0.002 && Math.abs(st.vx) < 0.01
        && Math.abs(st.ty - st.sy) < 0.002 && Math.abs(st.vy) < 0.01
        && Math.abs(st.skew) < 0.05 && Math.abs(st.vSkew) < 0.1
        && Math.abs(st.tTrack - st.track) < 0.002 && Math.abs(st.vTrack) < 0.01;
      if (settled) {
        st.sx = st.tx; st.sy = st.ty; st.skew = 0; st.track = st.tTrack;
        st.vx = 0; st.vy = 0; st.vSkew = 0; st.vTrack = 0;
        wrap.style.setProperty('--thumb-sx', st.tx.toFixed(4));
        wrap.style.setProperty('--thumb-sy', st.ty.toFixed(4));
        wrap.style.setProperty('--thumb-skew', '0deg');
        wrap.style.setProperty('--track-sy', st.tTrack.toFixed(4));
        activeSet.delete(wrap);
      }
    }
    rafId = activeSet.size > 0 ? requestAnimationFrame(step) : 0;
  }

  document.addEventListener('mouseover', (e) => {
    const host = getHost(e.target);
    if (!host || host.wrap.contains(e.relatedTarget)) return;
    const st = getState(host.wrap, host.input);
    st.hovered = true;
    host.wrap.classList.add('is-hovered');
    if (!st.active) {
      st.tx = 1.15; st.ty = 1.13; st.tTrack = 1.18;
      st.vx += 3.2; st.vy += 2.8; st.vTrack += 2.0;
    }
    kick(host.wrap);
  });

  document.addEventListener('mouseout', (e) => {
    const host = getHost(e.target);
    if (!host || host.wrap.contains(e.relatedTarget)) return;
    const st = getState(host.wrap, host.input);
    st.hovered = false;
    host.wrap.classList.remove('is-hovered');
    if (!st.active) {
      st.tx = 1; st.ty = 1; st.tTrack = 1;
      st.vx -= 1.8; st.vy -= 1.4; st.vTrack -= 1.1;
    }
    kick(host.wrap);
  });

  document.addEventListener('pointerdown', (e) => {
    const host = getHost(e.target);
    if (!host) return;
    const st = getState(host.wrap, host.input);
    st.active = true;
    st.lastVal = Number(host.input.value) || 0;
    host.wrap.classList.add('is-active');
    st.tx = 1.28; st.ty = 0.88; st.tTrack = 1.26;
    st.vx += 2.6; st.vy -= 3.0; st.vTrack += 1.8;
    kick(host.wrap);
  });

  const releaseAllActive = () => {
    for (const wrap of document.querySelectorAll('.lg-lens-slider.is-active')) {
      const st = states.get(wrap);
      wrap.classList.remove('is-active');
      if (!st) continue;
      st.active = false;
      st.tx = st.hovered ? 1.14 : 1;
      st.ty = st.hovered ? 1.12 : 1;
      st.tTrack = st.hovered ? 1.15 : 1;
      st.vx -= 2.8; st.vy += 3.4; st.vTrack -= 1.6;
      kick(wrap);
    }
  };
  window.addEventListener('pointerup', releaseAllActive);
  window.addEventListener('pointercancel', releaseAllActive);

  document.addEventListener('input', (e) => {
    const host = getHost(e.target);
    if (!host) return;
    setLgSliderPct(host.input);
    const st = getState(host.wrap, host.input);
    const cur = Number(host.input.value) || 0;
    const signedDelta = cur - st.lastVal;
    const delta = Math.abs(signedDelta);
    st.lastVal = cur;
    if (delta > 0) {
      const dir = signedDelta > 0 ? -1 : 1;
      st.vx += Math.min(4.2, 0.9 + delta * 0.5);
      st.vy -= Math.min(2.6, 0.6 + delta * 0.3);
      st.vSkew += dir * Math.min(115, 38 + delta * 16);
      kick(host.wrap);
    }
  });

  upgradeLgGlassSliders(document);
})();

function syncWakeSliderLabels() {
  const probSlider = document.getElementById('v2ProbSlider');
  const probLabel = document.getElementById('v2ProbSliderVal');
  if (probSlider && probLabel) {
    setLgSliderPct(probSlider);
    const pct = Math.max(0, Math.min(30, Math.round(Number(probSlider.value) || 0)));
    probLabel.textContent = pct === 0 ? '0%（仅点名唤醒）' : `${pct}%（约每 ${Math.max(1, Math.round(100 / pct))} 句接 1 次）`;
  }
  const hourSlider = document.getElementById('v2HourLimitSlider');
  const hourLabel = document.getElementById('v2HourLimitSliderVal');
  if (hourSlider && hourLabel) {
    setLgSliderPct(hourSlider);
    const lim = Math.max(5, Math.min(60, Math.round(Number(hourSlider.value) || 12)));
    const directFloor = Math.max(lim * 3, 60);
    hourLabel.textContent = `${lim} 次/时（@ 独立保底 ${directFloor} 次）`;
  }
  const stickerSlider = document.getElementById('v2StickerProbSlider');
  const stickerLabel = document.getElementById('v2StickerProbSliderVal');
  if (stickerSlider && stickerLabel) {
    setLgSliderPct(stickerSlider);
    const pct = Math.max(0, Math.min(100, Math.round(Number(stickerSlider.value) ?? 100)));
    stickerLabel.textContent = pct === 0
      ? '0%（已硬性禁发表情包）'
      : (pct >= 100 ? '100%（不限，按语境自主发）' : `${pct}%（最多 ${pct}% 回复回合允许配表情）`);
  }
  const concSlider = document.getElementById('v2ConcurrencySlider');
  const concLabel = document.getElementById('v2ConcurrencySliderVal');
  const concNote = document.getElementById('v2ConcurrencyRiskNote');
  if (concSlider && concLabel) {
    setLgSliderPct(concSlider);
    const rawConcVal = concSlider.value === '' ? 2 : Number(concSlider.value);
    const conc = rawConcVal === 0 ? 0 : (Number.isFinite(rawConcVal) && rawConcVal > 0 ? Math.min(16, Math.max(1, Math.round(rawConcVal))) : 2);
    if (conc === 0) {
      concLabel.textContent = '0（∞ 无限制 · 高风险）';
      concLabel.style.color = '#ef4444';
      if (concNote) {
        concNote.textContent = '🚨 无限制并发（0）：所有群聊与私聊消息立即并行唤醒，极易触发上游 API 429 限流/熔断与高额度消耗！';
        concNote.style.color = '#ef4444';
      }
    } else if (conc <= 2) {
      concLabel.textContent = `${conc} 路并发（推荐默认，超限自动排队）`;
      concLabel.style.color = 'var(--accent)';
      if (concNote) {
        concNote.textContent = `默认 ${conc} 路并发最稳：多群或群聊+私聊超出时自动排队依次回复，不会丢消息。`;
        concNote.style.color = '';
      }
    } else if (conc <= 6) {
      concLabel.textContent = `${conc} 路并发（⚠️ 注意限流风险）`;
      concLabel.style.color = '#f59e0b';
      if (concNote) {
        concNote.textContent = `⚠️ 风险提示：并发调高至 ${conc} 路会加快多群响应，但会提高瞬时 Token 消耗与触发上游 429 限流的概率，建议按实际活跃群数适度设置。`;
        concNote.style.color = '#f59e0b';
      }
    } else {
      concLabel.textContent = `${conc} 路并发（🚨 高风险）`;
      concLabel.style.color = '#ef4444';
      if (concNote) {
        concNote.textContent = `🚨 高并发风险警告：同时并发 ${conc} 个会话极易触发上游 API 429 限流/熔断保护并快速消耗周额度，仅建议临时测试或高配额度下使用！`;
        concNote.style.color = '#ef4444';
      }
    }
  }
}

document.getElementById('v2ProbSlider')?.addEventListener('input', function () {
  const recInput = document.getElementById('v2RecProb');
  if (recInput) recInput.value = (Number(this.value) / 100).toFixed(2);
  syncWakeSliderLabels();
});

document.getElementById('v2HourLimitSlider')?.addEventListener('input', function () {
  const hourInput = document.getElementById('v2MaxWakeHour');
  if (hourInput) hourInput.value = String(this.value);
  syncWakeSliderLabels();
});

document.getElementById('v2StickerProbSlider')?.addEventListener('input', function () {
  const spInput = document.getElementById('v2StickerSendProb');
  if (spInput) spInput.value = (Number(this.value) / 100).toFixed(2);
  syncWakeSliderLabels();
  if (typeof updateV2PromptOverheadCard === 'function') updateV2PromptOverheadCard();
});

document.getElementById('v2ConcurrencySlider')?.addEventListener('input', function () {
  syncWakeSliderLabels();
});

document.getElementById('v2ApplyWakeSlidersBtn')?.addEventListener('click', async function () {
  const probSlider = document.getElementById('v2ProbSlider');
  const hourSlider = document.getElementById('v2HourLimitSlider');
  const stickerSlider = document.getElementById('v2StickerProbSlider');
  const concSlider = document.getElementById('v2ConcurrencySlider');
  const msgEl = document.getElementById('v2SliderMsg');
  if (!probSlider || !hourSlider) return;
  const prob = Number((Number(probSlider.value) / 100).toFixed(2));
  const hourLimit = Math.max(5, Math.min(60, Math.round(Number(hourSlider.value) || 12)));
  const stickerProb = stickerSlider
    ? Math.min(1, Math.max(0, Number((Number(stickerSlider.value) / 100).toFixed(2))))
    : null;
  const concVal = concSlider && concSlider.value !== ''
    ? (() => {
        const raw = Number(concSlider.value);
        if (!Number.isFinite(raw)) return 2;
        const r = Math.round(raw);
        return r <= 0 ? 0 : Math.min(16, Math.max(1, r));
      })()
    : null;
  this.disabled = true;
  if (msgEl) {
    msgEl.textContent = '保存并同步中…';
    msgEl.className = 'meta';
  }
  try {
    const r = await api('/api/socialV2/config', 'POST', {
      wake: {
        recommendedProbability: prob,
        maxWakePerHour: hourLimit,
      },
      ...(stickerProb !== null ? { sticker: { sendProbability: stickerProb } } : {}),
      ...(concVal !== null ? { maxConcurrentTurns: concVal } : {}),
      forceSyncSessions: true,
    });
    if (r && r.ok) {
      try {
        const cp = await api('/api/socialV2/custom-preset', 'POST', { action: 'save' });
        if (cp?.ok && typeof renderV2CustomPresetCard === 'function') renderV2CustomPresetCard(cp.customPreset || null);
      } catch {}
      if (typeof loadV2Config === 'function') await loadV2Config();
      if (typeof syncV2PresetCards === 'function') syncV2PresetCards('custom');
      if (typeof renderV2WakeMonitor === 'function') void renderV2WakeMonitor();
      const countText = r.forceSyncedCount ? `，已刷新 ${r.forceSyncedCount} 个存量会话` : '';
      const stkText = stickerProb !== null ? ` · 表情 ${Math.round(stickerProb * 100)}%` : '';
      const concText = concVal !== null ? (concVal === 0 ? ' · 并发 无限制' : ` · 并发 ${concVal} 路`) : '';
      const riskWarn = concVal !== null && (concVal === 0 || concVal > 2) ? '（注意上游限流与额度消耗）' : '';
      if (msgEl) {
        msgEl.textContent = `✅ 已设为 ${Math.round(prob * 100)}% / 每小时 ${hourLimit} 次${stkText}${concText}${countText}`;
        msgEl.className = 'meta ok';
      }
      showConsoleToast(`✅ 设置已同步（${Math.round(prob * 100)}%，上限 ${hourLimit} 次/时${stkText}${concText}${countText}）${riskWarn}`);
    } else {
      if (msgEl) {
        msgEl.textContent = '❌ ' + (r?.error || '保存失败');
        msgEl.className = 'meta err';
      }
    }
  } catch (err) {
    if (msgEl) {
      msgEl.textContent = '❌ ' + (err?.message ?? err);
      msgEl.className = 'meta err';
    }
  } finally {
    this.disabled = false;
  }
});

/**
 * 同步服务端白名单快照；若当前没有未保存草稿，则同步刷新输入框。
 */
function applySavedWhitelistSnapshot(w) {
  if (!w || typeof w !== 'object') return;
  const ownerStr = w.ownerQQ != null ? String(w.ownerQQ).trim() : '';
  const gArr = (w.allow?.groups || []).map((x) => String(x).trim()).filter(Boolean);
  const pArr = (w.allow?.private || []).map((x) => String(x).trim()).filter(Boolean);
  wlSavedState = {
    ownerQQ: ownerStr,
    groups: new Set(gArr),
    privates: new Set(pArr),
    loaded: true,
  };
  if (!wlDraftDirty) {
    const ownerEl = document.getElementById('obOwnerQQ');
    const gEl = document.getElementById('obAllowGroups');
    const pEl = document.getElementById('obAllowPrivate');
    if (ownerEl && document.activeElement !== ownerEl) ownerEl.value = ownerStr;
    if (gEl && document.activeElement !== gEl) gEl.value = gArr.join(', ');
    if (pEl && document.activeElement !== pEl) pEl.value = pArr.join(', ');
  }
}

function setsEqual(a, b) {
  if (a.size !== b.size) return false;
  for (const item of a) {
    if (!b.has(item)) return false;
  }
  return true;
}

function computeWlDirty() {
  if (!wlSavedState.loaded) return false;
  const curOwner = String(document.getElementById('obOwnerQQ')?.value || '').trim();
  const curGroups = parseCsvIdSet('obAllowGroups');
  const curPrivates = parseCsvIdSet('obAllowPrivate');
  return curOwner !== wlSavedState.ownerQQ
    || !setsEqual(curGroups, wlSavedState.groups)
    || !setsEqual(curPrivates, wlSavedState.privates);
}

function syncWlSaveBar() {
  const bar = document.getElementById('wlSaveBar');
  const hint = document.getElementById('wlDirtyHint');
  const dirty = computeWlDirty();
  wlDraftDirty = dirty;
  if (!bar) return;
  bar.classList.toggle('is-dirty', dirty);
  if (dirty && hint) {
    const gCnt = parseCsvIdSet('obAllowGroups').size;
    const pCnt = parseCsvIdSet('obAllowPrivate').size;
    const curOwner = String(document.getElementById('obOwnerQQ')?.value || '').trim();
    hint.textContent = `白名单有未保存修改 · 已启用 ${gCnt} 个群、${pCnt} 位好友${curOwner ? ` · 管理员 ${curOwner}` : ''}`;
  }
}

function revertWhitelistDraft() {
  const ownerEl = document.getElementById('obOwnerQQ');
  const gEl = document.getElementById('obAllowGroups');
  const pEl = document.getElementById('obAllowPrivate');
  if (ownerEl) ownerEl.value = wlSavedState.ownerQQ || '';
  if (gEl) gEl.value = [...wlSavedState.groups].join(', ');
  if (pEl) pEl.value = [...wlSavedState.privates].join(', ');
  wlDraftDirty = false;
  syncWlSaveBar();
  if (typeof evaluateObQuotaRisk === 'function') evaluateObQuotaRisk();
  if (typeof renderUnifiedSessionsTable === 'function') renderUnifiedSessionsTable();
  if (typeof syncDrawerWhitelistButton === 'function') syncDrawerWhitelistButton();
  showConsoleToast('↩ 已恢复未保存的白名单与管理员修改');
}

async function fetchContactsQuietly({ manual = false } = {}) {
  const btn = document.getElementById('obLoadContactsBtn');
  const msg = document.getElementById('obContactsMsg');
  if (manual && btn) btn.disabled = true;
  if (manual && msg) {
    msg.textContent = '正在从 OneBot 机器人读取群与好友列表…';
    msg.className = 'meta';
  }
  try {
    const r = await api('/api/onebot/contacts');
    if (!r || !r.ok) {
      if (manual && msg) {
        msg.textContent = '⚠️ ' + (r?.error || 'OneBot 尚未连接，当前仅展示已配置白名单与已有会话（也可展开下方手动输入群号）');
        msg.className = 'meta err';
      }
      return;
    }

    const namePatch = {};
    for (const g of (r.groups || [])) {
      const gid = String(g.group_id || '').trim();
      if (!gid) continue;
      obLoadedGroupsMeta.set(gid, g);
      if (g.group_name) namePatch[`group:${gid}`] = g.group_name;
    }
    for (const f of (r.friends || [])) {
      const uid = String(f.user_id || '').trim();
      if (!uid) continue;
      if (r.self && String(r.self.user_id) === uid) continue;
      obLoadedFriendsMeta.set(uid, f);
      const fname = f.remark || f.nickname;
      if (fname) namePatch[`private:${uid}`] = fname;
    }
    if (typeof applyLiveSessionNames === 'function' && Object.keys(namePatch).length > 0) {
      applyLiveSessionNames(namePatch);
    }

    // 新用户尚未配置任何白名单且暂无会话时，自动切到「全部」视图方便直接拨开关勾选
    if (typeof maybeSwitchSessionsFilterForEmptySetup === 'function') {
      maybeSwitchSessionsFilterForEmptySetup();
    }
    if (typeof evaluateObQuotaRisk === 'function') evaluateObQuotaRisk();
    if (typeof renderUnifiedSessionsTable === 'function') renderUnifiedSessionsTable();

    if (manual && msg) {
      const gLen = r.groups?.length || 0;
      const fLen = r.friends?.length || 0;
      msg.textContent = `✅ 已同步 ${gLen} 个群聊、${fLen} 位好友（在下方列表切到「未启用」或「全部」即可开启新群白名单）。`;
      msg.className = 'meta ok';
    }
  } catch (err) {
    if (manual && msg) {
      msg.textContent = '❌ ' + (err?.message ?? err);
      msg.className = 'meta err';
    }
  } finally {
    if (manual && btn) btn.disabled = false;
  }
}

async function saveWhitelistChanges() {
  const saveBtn = document.getElementById('wlSaveBtn');
  const legacyBtn = document.getElementById('obSaveWhitelistBtn');
  const barMsg = document.getElementById('wlSaveMsg');
  const legacyMsg = document.getElementById('obWhitelistMsg');
  if (saveBtn) saveBtn.disabled = true;
  if (legacyBtn) legacyBtn.disabled = true;

  const splitIds = (v) => String(v || '').split(/[,，\s]+/).map((s) => s.trim()).filter(Boolean);
  const ownerRaw = String(document.getElementById('obOwnerQQ')?.value || '').trim();
  const dnGroupsEl = document.getElementById('dnGroups');
  const dnPrivateEl = document.getElementById('dnPrivate');
  const groupsList = splitIds(document.getElementById('obAllowGroups')?.value);
  const privateList = splitIds(document.getElementById('obAllowPrivate')?.value);
  const payload = {
    ownerQQ: ownerRaw || null,
    allow: {
      groups: groupsList,
      private: privateList,
    },
    ...(dnGroupsEl && dnPrivateEl ? {
      deny: {
        groups: splitIds(dnGroupsEl.value),
        private: splitIds(dnPrivateEl.value),
      },
    } : {}),
  };

  try {
    const r = await api('/api/whitelist', 'POST', payload);
    if (r && r.ok) {
      wlDraftDirty = false;
      applySavedWhitelistSnapshot({
        ownerQQ: ownerRaw || null,
        allow: { groups: groupsList, private: privateList },
      });
      syncWlSaveBar();
      const bar = document.getElementById('wlSaveBar');
      if (barMsg) { barMsg.textContent = '✅ 白名单与管理员已保存生效'; barMsg.className = 'meta ok'; }
      if (legacyMsg) { legacyMsg.textContent = '✅ 白名单与管理员已保存生效'; legacyMsg.className = 'meta ok'; }
      if (bar) {
        bar.classList.add('is-saved');
        setTimeout(() => {
          bar.classList.remove('is-saved');
          if (barMsg) barMsg.textContent = '';
        }, 1600);
      }
      showConsoleToast('✅ 白名单与管理员已保存');
      await refreshWhitelist();
      await refresh();
      if (typeof loadOnboardingConfig === 'function') void loadOnboardingConfig();
      if (typeof renderUnifiedSessionsTable === 'function') renderUnifiedSessionsTable();
      if (typeof syncDrawerWhitelistButton === 'function') syncDrawerWhitelistButton();
    } else {
      const errText = '❌ ' + (r?.error || '保存失败');
      if (barMsg) { barMsg.textContent = errText; barMsg.className = 'meta err'; }
      if (legacyMsg) { legacyMsg.textContent = errText; legacyMsg.className = 'meta err'; }
      showConsoleToast(errText);
    }
  } catch (err) {
    const errText = '❌ ' + (err?.message ?? err);
    if (barMsg) { barMsg.textContent = errText; barMsg.className = 'meta err'; }
    if (legacyMsg) { legacyMsg.textContent = errText; legacyMsg.className = 'meta err'; }
  } finally {
    if (saveBtn) saveBtn.disabled = false;
    if (legacyBtn) legacyBtn.disabled = false;
  }
}

document.getElementById('obLoadContactsBtn')?.addEventListener('click', () => void fetchContactsQuietly({ manual: true }));
document.getElementById('obSaveWhitelistBtn')?.addEventListener('click', () => void saveWhitelistChanges());
document.getElementById('wlSaveBtn')?.addEventListener('click', () => void saveWhitelistChanges());
document.getElementById('wlRevertBtn')?.addEventListener('click', revertWhitelistDraft);

['obOwnerQQ', 'obAllowGroups', 'obAllowPrivate'].forEach((inputId) => {
  document.getElementById(inputId)?.addEventListener('input', () => {
    syncWlSaveBar();
    if (typeof evaluateObQuotaRisk === 'function') evaluateObQuotaRisk();
    if (typeof renderUnifiedSessionsTable === 'function') renderUnifiedSessionsTable();
    if (typeof syncDrawerWhitelistButton === 'function') syncDrawerWhitelistButton();
  });
});

document.getElementById('openExternalBrowser').addEventListener('click', async function () {
  this.disabled = true;
  try {
    if (window.__CAT_MCP_APP__ && typeof window.__catMcpOpenBrowser === 'function') {
      await window.__catMcpOpenBrowser();
    } else {
      await api('/api/open-browser', 'POST', {});
    }
    showConsoleToast('🌐 已在系统默认浏览器免密打开全屏控制台');
  } catch (err) {
    showConsoleToast('打开浏览器失败：' + (err?.message ?? err));
  } finally {
    this.disabled = false;
  }
});

// 按钮点击跳转绑定（包含新插入的向导按钮）
document.querySelectorAll('[data-view]').forEach((button) => {
  if (button.__catViewBound) return;
  button.__catViewBound = true;
  button.addEventListener('click', () => {
    setConsolePage(button.dataset.view, { focus: true, target: button.dataset.target });
  });
});

// 首次加载时若无指定 hash 且尚未完成首次接入，自动展示「机器人接入」向导
var biliFormLoaded = false;
var biliActiveQrId = '';
var biliQrPollTimer = null;

async function initConsoleNavigation() {
  const initialPage = window.__consoleInitialPage || location.hash.slice(1);
  setConsolePage(initialPage || 'overview', { updateHash: false, focus: Boolean(initialPage) });
  if (currentConsolePage === 'onboarding' || currentConsoleGroup === 'sessions') return;
  await loadOnboardingConfig();
  if (initialPage || location.hash || currentConsolePage !== 'overview') return;
  const hasAccess = ['obOwnerQQ', 'obAllowGroups', 'obAllowPrivate'].some(id => document.getElementById(id).value.trim());
  if (!hasAccess) setConsolePage('onboarding', { updateHash: false });
}
if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', initConsoleNavigation, { once: true });
} else {
  queueMicrotask(initConsoleNavigation);
}

let pollBusy = false;
async function runPeriodicConsolePoll() {
  if (document.hidden || pollBusy) return;
  pollBusy = true;
  try {
    const tasks = [refresh(), refreshSessions(), refreshPending(), refreshSocialStatus(), refreshSlang()];
    if (currentConsoleGroup === 'persona') tasks.push(refreshRoles());
    if (currentConsolePage === 'bilibili' && typeof refreshBiliAdmin === 'function') tasks.push(refreshBiliAdmin({ fillForm: false }));
    await Promise.allSettled(tasks);
  } finally {
    pollBusy = false;
  }
}
document.getElementById('refreshRolesBtn')?.addEventListener('click', async () => {
  await refreshRoles({ force: true });
  showConsoleToast('已刷新人格角色卡列表');
});

// ── 跨端共享记忆账本控制器 ────────────────────────────────────────────────
function fillSharedMemoryForm(cfg) {
  if (!cfg || typeof cfg !== 'object') return;
  document.getElementById('smEnabled').checked = cfg.enabled !== false;
  document.getElementById('smInjectOwner').checked = cfg.injectOwnerPrivate !== false;
  document.getElementById('smInjectGroup').checked = cfg.injectGroupPublic !== false;
  document.getElementById('smAllowCatWrite').checked = cfg.allowCatWritePublic !== false;
  document.getElementById('smInjectMax').value = String(cfg.promptInjectMax ?? 12);
  smFormInitialized = true;
}

let smListReqSeq = 0;

async function refreshSharedMemory({ fillForm = false } = {}) {
  const box = document.getElementById('smEntryList');
  if (!box) return;
  const reqFilter = smCurrentFilter;
  const seq = ++smListReqSeq;
  try {
    const q = new URLSearchParams();
    if (reqFilter === 'owner' || reqFilter === 'public') q.set('visibility', reqFilter);
    else if (reqFilter === 'group_fun') q.set('category', 'group_fun');
    q.set('limit', '100');
    const r = await api('/api/shared-memory/admin/list?' + q.toString());
    if (seq !== smListReqSeq || reqFilter !== smCurrentFilter) return;
    if (!r || !r.ok) {
      box.innerHTML = `<span class="meta err">读取失败：${esc(r?.error || '未知错误')}</span>`;
      return;
    }
    if (fillForm && r.config) fillSharedMemoryForm(r.config);
    const items = Array.isArray(r.items) ? r.items : [];
    if (!items.length) {
      box.innerHTML = '<div class="empty-state"><strong>暂无匹配的跨端共享记忆</strong><p>你可以在上方手动添加，或直接在桌面客户端对 AI 说「帮我记进机器人共享记忆：…」。</p></div>';
      return;
    }
    const catMap = {
      preference: '❤️ 偏好约定',
      event: '📅 近期动态',
      note: '📌 备忘笔记',
      group_fun: '🐾 群聊见闻',
    };
    box.replaceChildren();
    for (const it of items) {
      const row = document.createElement('div');
      row.className = 'sm-entry-item' + (it.pinned ? ' is-pinned' : '');
      const left = document.createElement('div');
      left.style.flex = '1';
      left.style.minWidth = '220px';

      const badges = document.createElement('div');
      badges.style.display = 'flex';
      badges.style.gap = '6px';
      badges.style.flexWrap = 'wrap';
      badges.style.alignItems = 'center';
      badges.style.marginBottom = '4px';

      const visPill = document.createElement('span');
      visPill.className = 'pill ' + (it.visibility === 'owner' ? 'r' : 'g');
      visPill.textContent = it.visibility === 'owner' ? '🔒 主人私密' : '🌐 公开日常';
      badges.appendChild(visPill);

      const catPill = document.createElement('span');
      catPill.className = 'pill b';
      catPill.textContent = catMap[it.category] || '📌 记忆';
      badges.appendChild(catPill);

      if (it.pinned) {
        const pinPill = document.createElement('span');
        pinPill.className = 'pill y';
        pinPill.textContent = '📌 置顶常驻';
        badges.appendChild(pinPill);
      }

      const srcMeta = document.createElement('span');
      srcMeta.className = 'meta';
      const timeStr = it.updatedAt ? new Date(it.updatedAt).toLocaleString('zh-CN', { hour12: false }) : '';
      srcMeta.textContent = `来源: ${it.source || 'desktop'}${timeStr ? ' · ' + timeStr : ''}`;
      badges.appendChild(srcMeta);

      const contentDiv = document.createElement('div');
      contentDiv.textContent = it.content;
      left.append(badges, contentDiv);

      const actions = document.createElement('div');
      actions.className = 'row';
      actions.style.gap = '6px';

      const pinBtn = document.createElement('button');
      pinBtn.type = 'button';
      pinBtn.className = 'small';
      pinBtn.textContent = it.pinned ? '取消置顶' : '置顶';
      pinBtn.addEventListener('click', async () => {
        await api('/api/shared-memory/admin/update', 'POST', { id: it.id, pinned: !it.pinned });
        await refreshSharedMemory();
      });

      const visBtn = document.createElement('button');
      visBtn.type = 'button';
      visBtn.className = 'small';
      visBtn.textContent = it.visibility === 'owner' ? '转为公开' : '设为主人私密';
      visBtn.addEventListener('click', async () => {
        const nextV = it.visibility === 'owner' ? 'public' : 'owner';
        const resUp = await api('/api/shared-memory/admin/update', 'POST', { id: it.id, visibility: nextV });
        if (!resUp.ok) showConsoleToast('❌ ' + (resUp.error || '修改失败'));
        await refreshSharedMemory();
      });

      const delBtn = document.createElement('button');
      delBtn.type = 'button';
      delBtn.className = 'small danger';
      delBtn.textContent = '删除';
      delBtn.addEventListener('click', async () => {
        await api('/api/shared-memory/admin/delete', 'POST', { id: it.id });
        await refreshSharedMemory();
      });

      actions.append(pinBtn, visBtn, delBtn);
      row.append(left, actions);
      box.appendChild(row);
    }
  } catch (err) {
    if (seq !== smListReqSeq || reqFilter !== smCurrentFilter) return;
    box.innerHTML = `<span class="meta err">加载失败：${esc(err?.message ?? err)}</span>`;
  }
}

document.getElementById('smSaveCfgBtn')?.addEventListener('click', async function () {
  this.disabled = true;
  const msgEl = document.getElementById('smCfgMsg');
  msgEl.textContent = '保存中…';
  msgEl.className = 'meta';
  try {
    const payload = {
      enabled: document.getElementById('smEnabled').checked,
      injectOwnerPrivate: document.getElementById('smInjectOwner').checked,
      injectGroupPublic: document.getElementById('smInjectGroup').checked,
      allowCatWritePublic: document.getElementById('smAllowCatWrite').checked,
      promptInjectMax: Number(document.getElementById('smInjectMax').value ?? 12),
    };
    const r = await api('/api/shared-memory/admin/config', 'POST', { config: payload });
    if (r.ok) {
      fillSharedMemoryForm(r.config);
      msgEl.textContent = '✅ 已保存并立即生效';
      msgEl.className = 'meta ok';
      showConsoleToast('已保存跨端共享记忆设置');
    } else {
      msgEl.textContent = '❌ ' + (r.error || '保存失败');
      msgEl.className = 'meta err';
    }
  } finally {
    this.disabled = false;
  }
});

document.getElementById('smAddBtn')?.addEventListener('click', async function () {
  const inputEl = document.getElementById('smNewContent');
  const content = inputEl.value.trim();
  if (!content) {
    showConsoleToast('请先输入要记住的内容');
    return;
  }
  this.disabled = true;
  try {
    const r = await api('/api/shared-memory/admin/upsert', 'POST', {
      content,
      visibility: document.getElementById('smNewVis').value,
      category: document.getElementById('smNewCat').value,
      pinned: document.getElementById('smNewPinned').checked,
      source: 'console',
    });
    if (r.ok) {
      inputEl.value = '';
      document.getElementById('smNewPinned').checked = false;
      showConsoleToast(r.downgradedToOwner
        ? '⚠️ 检测到敏感路径/凭据特征，已自动保护性存入「🔒主人私密」层'
        : '✅ 已写入跨端共享记忆');
      await refreshSharedMemory();
    } else {
      showConsoleToast('❌ ' + (r.error || '写入失败'));
    }
  } finally {
    this.disabled = false;
  }
});

document.getElementById('smNewContent')?.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && !e.isComposing) {
    e.preventDefault();
    document.getElementById('smAddBtn')?.click();
  }
});

document.querySelectorAll('#smFilterTabs [data-sm-filter]').forEach((btn) => {
  btn.addEventListener('click', () => {
    smCurrentFilter = btn.dataset.smFilter || 'all';
    document.querySelectorAll('#smFilterTabs [data-sm-filter]').forEach((b) => {
      b.classList.toggle('active', b === btn);
    });
    void refreshSharedMemory();
  });
});

document.getElementById('smRefreshBtn')?.addEventListener('click', () => void refreshSharedMemory({ fillForm: false }));
document.getElementById('smClearBtn')?.addEventListener('click', async () => {
  const visLabel = smCurrentFilter === 'owner'
    ? '主人私密'
    : smCurrentFilter === 'public'
      ? '公开日常'
      : smCurrentFilter === 'group_fun'
        ? '群聊见闻'
        : '全部';
  if (!(await uiConfirm(`确定要清空「${visLabel}」跨端共享记忆吗？`))) return;
  const payload = smCurrentFilter === 'group_fun'
    ? { visibility: 'all', category: 'group_fun' }
    : { visibility: (smCurrentFilter === 'owner' || smCurrentFilter === 'public') ? smCurrentFilter : 'all', category: 'all' };
  const r = await api('/api/shared-memory/admin/clear', 'POST', payload);
  if (r.ok) {
    showConsoleToast(`已清空 ${r.removedCount || 0} 条共享记忆`);
    await refreshSharedMemory();
  }
});

document.getElementById('cgSaveBtn')?.addEventListener('click', async function () {
  this.disabled = true;
  const msgEl = document.getElementById('cgStatusMsg');
  msgEl.textContent = '保存中…';
  msgEl.className = 'meta';
  try {
    const rawIdle = String(document.getElementById('cgIdleMinutes')?.value ?? '').trim();
    const rawCarry = String(document.getElementById('cgCarryover')?.value ?? '').trim();
    const payload = {
      enabled: document.getElementById('cgEnabled').checked,
      maxContextTokens: Number(document.getElementById('cgMaxTokens').value) || 80000,
      maxTurnsPerConv: Number(document.getElementById('cgMaxTurns').value) || 25,
      idleResetMinutes: rawIdle === '' ? 55 : Number(rawIdle),
      carryoverMessages: rawCarry === '' ? 14 : Number(rawCarry),
    };
    const r = await api('/api/context-guard', 'POST', { contextGuard: payload });
    if (r.ok && r.contextGuard) {
      fillContextGuardForm(r.contextGuard);
      msgEl.textContent = `✅ 已生效（上限 ${fmtCtxTokens(r.contextGuard.maxContextTokens)} / ${r.contextGuard.maxTurnsPerConv} 轮 / 空闲 ${r.contextGuard.idleResetMinutes}m 防暴击）`;
      msgEl.className = 'meta ok';
      showConsoleToast('已保存上下文定量换新护栏');
      await refreshSessions();
    } else {
      msgEl.textContent = '❌ ' + (r.error || '保存失败');
      msgEl.className = 'meta err';
    }
  } catch (err) {
    msgEl.textContent = '❌ ' + (err?.message ?? err);
    msgEl.className = 'meta err';
  } finally {
    this.disabled = false;
  }
});

document.getElementById('cgCompactAllBtn')?.addEventListener('click', async function () {
  this.disabled = true;
  const msgEl = document.getElementById('cgStatusMsg');
  msgEl.textContent = '正在归档旧长上下文…';
  msgEl.className = 'meta';
  try {
    const r = await api('/api/context-guard/compact', 'POST', { all: true });
    if (r.ok) {
      const totalFreed = (r.compacted || []).reduce((acc, x) => acc + (Number(x.prevTokens) || 0), 0);
      msgEl.textContent = r.compactedCount > 0
        ? `🧹 已无损瘦身 ${r.compactedCount} 个会话，合计释放 ${fmtCtxTokens(totalFreed)} 历史上下文（记忆与角色卡完整保留）`
        : '✨ 所有会话当前均已是干净轻量状态，无需瘦身';
      msgEl.className = 'meta ok';
      showConsoleToast(msgEl.textContent);
      await refreshSessions();
    } else {
      msgEl.textContent = '❌ ' + (r.error || '执行失败');
      msgEl.className = 'meta err';
    }
  } catch (err) {
    msgEl.textContent = '❌ ' + (err?.message ?? err);
    msgEl.className = 'meta err';
  } finally {
    this.disabled = false;
  }
});


// ── 热插拔扩展插件 & 表情包批量运维面板（operations 页签）────────────────────
function renderExtensionsTable(data) {
  const listEl = document.getElementById('extList');
  const dirEl = document.getElementById('extDirHint');
  if (dirEl && data?.stats?.extensionsDir) {
    dirEl.textContent = `目录：${data.stats.extensionsDir}`;
  }
  if (!listEl) return;
  const list = Array.isArray(data?.extensions) ? data.extensions : [];
  if (!list.length) {
    listEl.innerHTML = '<div class="meta">当前未加载活动扩展；可在数据目录 <code>extensions/</code> 中把 <code>_example-ping.example.mjs</code> 改名为 <code>ping.mjs</code> 测试热加载。</div>';
    return;
  }
  let html = '<table><tr><th>扩展名 / ID</th><th>版本</th><th>能力</th><th>状态</th><th>统计 / 错误</th><th>操作</th></tr>';
  for (const ext of list) {
    const caps = [
      ...(ext.commands || []).map((c) => `<code>${esc(c)}</code>`),
      ...(ext.hooks || []).map((h) => `<span class="pill b">${esc(h)}</span>`),
    ].join(' ') || '<span class="meta">无</span>';
    const stateBadge = ext.loadFailed
      ? '<span class="pill r">加载失败</span>'
      : (ext.enabled ? '<span class="pill g">已启用</span>' : '<span class="pill y">已停用</span>');
    const statLine = `命中 ${Number(ext.hitCount) || 0} · 异常 ${Number(ext.errorCount) || 0}`
      + (ext.lastError ? `<div class="meta err">${esc(ext.lastError)}</div>` : '');
    html += '<tr>'
      + `<td><b>${esc(ext.name)}</b> <code style="font-size:11px">${esc(ext.id)}</code><div class="meta">${esc(ext.description || ext.fileName || '')}</div></td>`
      + `<td>${esc(ext.version || '1.0.0')}</td>`
      + `<td>${caps}</td>`
      + `<td>${stateBadge}</td>`
      + `<td class="meta">${statLine}</td>`
      + `<td><button type="button" class="small" data-ext-toggle="${esc(ext.id)}" data-ext-next="${ext.enabled ? '0' : '1'}" ${ext.loadFailed ? 'disabled' : ''}>${ext.enabled ? '停用' : '启用'}</button></td>`
      + '</tr>';
  }
  listEl.innerHTML = html + '</table>';
  listEl.querySelectorAll('[data-ext-toggle]').forEach((btn) => btn.addEventListener('click', async () => {
    const id = btn.dataset.extToggle;
    const enabled = btn.dataset.extNext === '1';
    btn.disabled = true;
    try {
      const r = await api('/api/extensions/toggle', 'POST', { id, enabled });
      if (r?.ok) {
        renderExtensionsTable(r);
        showConsoleToast(`扩展 ${id} 已${enabled ? '启用' : '停用'}`);
      } else {
        uiAlert('❌ ' + (r?.error || '操作失败'));
      }
    } finally {
      btn.disabled = false;
    }
  }));
}

async function refreshExtensionsPanel() {
  if (!document.getElementById('extList')) return;
  try {
    const r = await api('/api/extensions');
    if (r?.ok) renderExtensionsTable(r);
  } catch {}
}

document.getElementById('extReloadBtn')?.addEventListener('click', async function () {
  this.disabled = true;
  try {
    const r = await api('/api/extensions/reload', 'POST', {});
    if (r?.ok) {
      renderExtensionsTable(r);
      showConsoleToast(`已热重载扩展目录（当前 ${r.extensions?.length || 0} 个）`);
    } else {
      uiAlert('❌ ' + (r?.error || '重载失败'));
    }
  } finally {
    this.disabled = false;
  }
});

function readFileAsBase64(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error(`读取 ${file.name} 失败`));
    reader.readAsDataURL(file);
  });
}

async function uploadStickerBatchFiles(fileList) {
  const outEl = document.getElementById('stickerOpsResult');
  const rawFiles = Array.from(fileList || []).filter((f) => f && f.size > 0).slice(0, 30);
  if (!rawFiles.length) return;
  const pack = (document.getElementById('stickerBatchPack')?.value || 'custom').trim() || 'custom';
  if (outEl) outEl.innerHTML = `<span class="meta">正在校验并计算 ${rawFiles.length} 张表情的 MD5 + dHash 指纹…</span>`;
  try {
    const payloadFiles = await Promise.all(rawFiles.map(async (f) => ({
      name: f.name,
      dataBase64: await readFileAsBase64(f),
    })));
    const r = await api('/api/stickers/batch-import', 'POST', { pack, files: payloadFiles });
    if (r?.ok) {
      const skippedHtml = (r.skipped || []).map((s) => `<li><code>${esc(s.name)}</code>：${esc(s.reason)}${s.duplicateOf ? ' → 重复于 ' + esc(s.duplicateOf) : ''}</li>`).join('');
      if (outEl) {
        outEl.innerHTML = `<div class="meta ok">✅ 批量入库完成（分组 <b>${esc(r.pack)}</b>）：成功 <b>${r.importedCount}</b> 张，跳过 <b>${r.skippedCount}</b> 张（总库存 ${r.total || 0} 条）</div>`
          + (skippedHtml ? `<ul style="margin:6px 0 0 18px;font-size:12px">${skippedHtml}</ul>` : '');
      }
      showConsoleToast(`成功入库 ${r.importedCount} 张表情包`);
    } else if (outEl) {
      outEl.innerHTML = `<span class="meta err">❌ ${esc(r?.error || '入库失败')}</span>`;
    }
  } catch (err) {
    if (outEl) outEl.innerHTML = `<span class="meta err">❌ ${esc(err?.message ?? err)}</span>`;
  }
}

async function runStickerDedup(dryRun) {
  const outEl = document.getElementById('stickerOpsResult');
  if (!dryRun && !(await uiConfirm('确认清理检测到的 dHash/MD5 重复表情吗？仅会删除用户本地重复图片，内置表情不会被删改。'))) return;
  if (outEl) outEl.innerHTML = `<span class="meta">${dryRun ? '正在扫描表情包 MD5 与 dHash 相似度…' : '正在清理重复表情…'}</span>`;
  try {
    const r = await api('/api/stickers/dedup-scan', 'POST', { dryRun, maxDistance: 6 });
    if (!r?.ok) {
      if (outEl) outEl.innerHTML = `<span class="meta err">❌ ${esc(r?.error || '扫描失败')}</span>`;
      return;
    }
    const groupsHtml = (r.groups || []).slice(0, 12).map((g) => {
      const dups = (g.duplicates || []).map((d) => `<code>${esc(d.id)}</code>(${esc(d.reason)}, d=${d.distance})`).join('、');
      return `<li>保留 <code>${esc(g.keepId)}</code>（${esc(g.keepDesc)}） ← 重复：${dups}</li>`;
    }).join('');
    if (outEl) {
      outEl.innerHTML = `<div class="meta ok">🔍 扫描 ${r.totalScanned} 条（补算指纹 ${r.hashedCount || 0} 条），检出重复 <b>${r.totalDuplicates}</b> 条`
        + (dryRun ? '（预检模式，未删文件）' : `，已清理条目 ${r.removedCount} 条 / 本地文件 ${r.removedFiles} 个`)
        + `</div>`
        + (groupsHtml ? `<ul style="margin:6px 0 0 18px;font-size:12px">${groupsHtml}</ul>` : '');
    }
  } catch (err) {
    if (outEl) outEl.innerHTML = `<span class="meta err">❌ ${esc(err?.message ?? err)}</span>`;
  }
}

document.getElementById('stickerBatchPickBtn')?.addEventListener('click', () => {
  document.getElementById('stickerBatchFileInput')?.click();
});
document.getElementById('stickerBatchFileInput')?.addEventListener('change', (ev) => {
  void uploadStickerBatchFiles(ev.target.files);
  ev.target.value = '';
});
(() => {
  const dz = document.getElementById('stickerDropZone');
  if (!dz) return;
  dz.addEventListener('click', () => document.getElementById('stickerBatchFileInput')?.click());
  dz.addEventListener('dragover', (ev) => { ev.preventDefault(); dz.style.borderColor = 'var(--accent)'; });
  dz.addEventListener('dragleave', () => { dz.style.borderColor = 'var(--border-subtle)'; });
  dz.addEventListener('drop', (ev) => {
    ev.preventDefault();
    dz.style.borderColor = 'var(--border-subtle)';
    if (ev.dataTransfer?.files?.length) void uploadStickerBatchFiles(ev.dataTransfer.files);
  });
})();
document.getElementById('stickerDedupScanBtn')?.addEventListener('click', () => void runStickerDedup(true));
document.getElementById('stickerDedupCleanBtn')?.addEventListener('click', () => void runStickerDedup(false));
document.getElementById('stickerAutoTagBtn')?.addEventListener('click', async function () {
  this.disabled = true;
  const outEl = document.getElementById('stickerOpsResult');
  if (outEl) outEl.innerHTML = '<span class="meta">正在批量补全缺少备注/标签的表情…</span>';
  try {
    const r = await api('/api/stickers/auto-tag', 'POST', { limit: 30 });
    if (r?.ok) {
      const sample = (r.updated || []).slice(0, 10).map((u) => `<li><code>${esc(u.id)}</code> → [${esc((u.tags || []).join(', '))}] ${esc(u.localNote)}</li>`).join('');
      if (outEl) {
        outEl.innerHTML = `<div class="meta ok">🏷️ 扫描 ${r.scanned} 条，待补标 ${r.candidates} 条，已自动打标 <b>${r.updatedCount}</b> 条</div>`
          + (sample ? `<ul style="margin:6px 0 0 18px;font-size:12px">${sample}</ul>` : '');
      }
      showConsoleToast(`已自动打标 ${r.updatedCount} 条表情`);
    } else if (outEl) {
      outEl.innerHTML = `<span class="meta err">❌ ${esc(r?.error || '自动打标失败')}</span>`;
    }
  } finally {
    this.disabled = false;
  }
});
