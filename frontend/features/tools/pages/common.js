// 工具专属页面公共工具：转义、插件调用、结果解析与复制。
export function escapeHtml(value = '') {
  return String(value).replace(/[&<>"']/g, (c) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[c]));
}

export function parseResult(raw) {
  const text = String(raw ?? '');
  try {
    return JSON.parse(text);
  } catch (_) {
    return { ok: false, error: text || '插件返回空内容' };
  }
}

export async function callAction(invokeTool, key, action, args = {}) {
  const raw = await invokeTool(key, action, JSON.stringify(args));
  return parseResult(raw);
}

export function formatMessage(result) {
  if (!result || typeof result !== 'object') return String(result ?? '');
  if (result.error) return String(result.error);
  if (result.message) return String(result.message);
  return JSON.stringify(result, null, 2);
}

export async function copyText(text) {
  const value = String(text ?? '');
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch (_) { /* 回退到 execCommand */ }
  const ta = document.createElement('textarea');
  ta.value = value;
  ta.style.position = 'fixed';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  ta.select();
  let ok = false;
  try { ok = document.execCommand('copy'); } catch (_) { /* 忽略 */ }
  document.body.removeChild(ta);
  return ok;
}

export function pageHeader({ icon, name, description, backLabel = '返回小工具' }) {
  return `
    <header class="workspace-page-header">
      <button class="workspace-back" data-page-back>← ${escapeHtml(backLabel)}</button>
      <div class="workspace-page-title">
        <span class="workspace-page-icon">${escapeHtml(icon || '🧩')}</span>
        <div>
          <h1>${escapeHtml(name)}</h1>
          <p>${escapeHtml(description || '')}</p>
        </div>
      </div>
    </header>`;
}
