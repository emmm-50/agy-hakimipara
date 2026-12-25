import { truncateText } from './md-to-plain.js';

export function snapshotVisibleMessagesV2(packet) {
  return [...packet.messages, ...packet.recent, ...(packet.trigger && !packet.trigger.preview ? [packet.trigger] : [])];
}

function formatCompactChatLineV2(msg, visibleIds) {
  if (!msg) return '';
  if (typeof msg === 'string') return msg;
  const at = msg.at ? `${msg.at} ` : '';
  const who = msg.isSelf
    ? '我'
    : `${msg.isOwner ? '【主人】' : ''}${msg.sender || msg.userId || '群友'}`;
  let body = String(msg.text || msg.plain || '').trim();
  if (msg.hasMedia && msg.messageId) {
    const mediaList = Array.isArray(msg.media) ? msg.media : [];
    const firstSummary = String(mediaList[0]?.summary || '[图片]').replace(/^\[|\]$/g, '') || '图片';
    const countSuffix = mediaList.length > 1 ? `×${mediaList.length}` : '';
    const mediaTag = `[${firstSummary}${countSuffix} messageId=${msg.messageId}]`;
    if (!body || body === '[图片]' || body === '[动画表情]' || body === `[${firstSummary}]`) {
      body = mediaTag;
    } else {
      body = `${body} [messageId=${msg.messageId}]`;
    }
  }
  if (Array.isArray(msg.forwardIds) && msg.forwardIds.length) {
    body = `${body ? `${body} ` : ''}[forwardId=${msg.forwardIds.join(',')}]`;
  }
  if (msg.quote) {
    const ref = msg.replyToMessageId;
    const excerpt = visibleIds.has(ref) ? '' : truncateText(msg.quote.text, 140);
    if (ref) visibleIds.add(ref);
    return `${at}${who} → ${msg.quote.sender || '群友'}${excerpt ? `「${excerpt}」` : ''}: ${body || '(空消息)'}`;
  }
  return `${at}${who}: ${body || '(空消息)'}`;
}

export function formatWakeSnapshotCompactV2(snapshot) {
  if (!snapshot) return '';
  const lines = [];
  const visibleIds = new Set(snapshotVisibleMessagesV2(snapshot).map((m) => m.messageId).filter(Boolean));
  if (snapshot.recent.length > 0) {
    lines.push(snapshot.focused ? '【相关前情】' : '【近期参考】');
    for (const msg of snapshot.recent) {
      const line = formatCompactChatLineV2(msg, visibleIds);
      if (line) lines.push(line);
    }
    if (Array.isArray(snapshot.messages) && snapshot.messages.length > 0) {
      lines.push('【新增消息】');
    }
  }
  if (Array.isArray(snapshot.messages)) {
    const triggerSeq = !snapshot.trigger && snapshot.triggerSeq > 0 ? snapshot.triggerSeq : 0;
    const lastIdx = snapshot.messages.length - 1;
    for (let i = 0; i <= lastIdx; i++) {
      const msg = snapshot.messages[i];
      const line = formatCompactChatLineV2(msg, visibleIds);
      if (line) lines.push(triggerSeq && i < lastIdx && msg?.seq === triggerSeq ? `[触发] ${line}` : line);
    }
  }
  if (snapshot.trigger) {
    const tLine = formatCompactChatLineV2(snapshot.trigger, visibleIds);
    if (tLine) lines.push(`[触发] ${tLine}`);
  }
  return lines.join('\n');
}

export function dedupeSessionMemoryInjectionV2(st, rawText) {
  const clean = String(rawText || '').trim();
  if (!clean) return { text: '', addedLines: [] };
  const seen = st?.injectedMemoryLines instanceof Set ? st.injectedMemoryLines : null;
  if (!seen || seen.size === 0) {
    const addedLines = clean.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('【'));
    return { text: clean, addedLines };
  }
  const rawLines = clean.split('\n');
  const kept = [];
  const addedLines = [];
  let pendingHeader = '';
  for (const line of rawLines) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    if (trimmed.startsWith('【')) {
      pendingHeader = line;
      continue;
    }
    if (seen.has(trimmed)) continue;
    if (pendingHeader) {
      kept.push(pendingHeader);
      pendingHeader = '';
    }
    kept.push(line);
    addedLines.push(trimmed);
  }
  return { text: kept.join('\n'), addedLines };
}
