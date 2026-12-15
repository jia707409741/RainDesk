// 专属页面：压缩与分卷。左侧压缩设置，右侧结果与分卷合并。
// 与 txt2db / mybatis 等专属页面保持一致的紧凑布局。
import { escapeHtml, callAction, pageHeader } from './common.js';
import { pickTextFile, pickExportDir, pickExportFile } from '../api.js';

function defaultsFor(tool, actionId) {
  const action = (tool.actions || []).find((a) => a.id === actionId);
  const out = {};
  (action?.fields || []).forEach((f) => { out[f.key] = f.default ?? ''; });
  return out;
}

function optionsHtml(options, selected) {
  return (options || []).map((o) =>
    `<option value="${escapeHtml(o.value)}" ${o.value === selected ? 'selected' : ''}>${escapeHtml(o.label)}</option>`
  ).join('');
}

function template(tool) {
  const d = defaultsFor(tool, 'compress');
  const formatOptions = optionsHtml([
    { label: 'TAR.GZ（推荐，tar 包 + gzip）', value: 'tar.gz' },
    { label: 'ZIP（通用）', value: 'zip' },
    { label: '7Z（压缩率最高）', value: '7z' },
    { label: 'TAR（仅打包不压缩）', value: 'tar' },
  ], d.format || 'tar.gz');
  const levelOptions = optionsHtml([
    { label: '0 · 仅打包（最快）', value: '0' },
    { label: '1 · 快速', value: '1' },
    { label: '6 · 标准（推荐）', value: '6' },
    { label: '9 · 最小体积', value: '9' },
  ], d.level || '6');

  return `${pageHeader({ icon: tool.icon, name: tool.name, description: tool.description })}
    <div class="workspace-page-body compress-page">
      <section class="workspace-panel compress-form-panel">
        <div class="workspace-panel-head">
          <h2>压缩设置</h2>
          <span class="workspace-panel-hint">支持多个文件 / 文件夹一起打包</span>
        </div>
        <div class="import-grid">
          <div class="import-field import-field-wide">
            <label>要压缩的文件 / 文件夹（每行一个完整路径）</label>
            <div class="compress-inline">
              <textarea class="workspace-input compress-sources" data-role="sources" spellcheck="false"
                placeholder="E:/data/photos&#10;E:/data/report.docx"></textarea>
              <div class="compress-pick-col">
                <button class="btn btn-secondary btn-sm" data-act="add-file">添加文件</button>
                <button class="btn btn-secondary btn-sm" data-act="add-dir">添加文件夹</button>
                <button class="btn btn-secondary btn-sm" data-act="clear-sources">清空</button>
              </div>
            </div>
          </div>
          <div class="import-field import-field-wide">
            <label>输出压缩包路径</label>
            <div class="compress-inline">
              <input class="workspace-input" type="text" data-role="output"
                placeholder="E:/backup/data.tar.gz（留空自动命名）" spellcheck="false"/>
              <button class="btn btn-secondary btn-sm" data-act="pick-output">选择位置</button>
            </div>
          </div>
          <div class="import-field">
            <label>压缩格式</label>
            <select class="workspace-input" data-role="format">${formatOptions}</select>
          </div>
          <div class="import-field">
            <label>压缩级别</label>
            <select class="workspace-input" data-role="level">${levelOptions}</select>
          </div>
          <div class="import-field import-field-wide">
            <label>分卷大小（留空或 0 = 不分卷）</label>
            <input class="workspace-input" type="text" data-role="volumeSize"
              placeholder="如 500MB / 1GB / 650(CD) / 4480(DVD)" spellcheck="false"/>
          </div>
        </div>
        <div class="workspace-panel-actions">
          <button class="btn btn-primary" data-act="compress">压缩打包</button>
          <button class="btn btn-secondary btn-sm" data-act="help">使用说明</button>
        </div>
      </section>

      <section class="workspace-panel compress-result-panel">
        <div class="workspace-panel-head">
          <h2>结果</h2>
          <span class="workspace-panel-hint" data-role="status">尚未压缩</span>
        </div>
        <div data-role="result">
          <div class="compress-empty">填写来源并设置格式后，点「压缩打包」。支持分卷，压缩后可在此合并分卷。</div>
        </div>
        <div class="compress-merge">
          <div class="compress-merge-head">
            <span>合并分卷</span>
            <span class="workspace-panel-hint">把 .001 / .002 拼回原始归档</span>
          </div>
          <div class="compress-inline">
            <input class="workspace-input" type="text" data-role="mergeBase"
              placeholder="E:/backup/data.tar.gz.001（或基本名）" spellcheck="false"/>
            <button class="btn btn-secondary btn-sm" data-act="merge">合并</button>
          </div>
        </div>
        <div class="compress-help hidden" data-role="help"></div>
      </section>
    </div>`;
}

export function createCompressPage({ tool, invokeTool, notify }) {
  const root = document.createElement('section');
  root.className = 'view workspace-page hidden';
  root.id = 'workspacePageCompress';
  root.innerHTML = template(tool);

  const el = {
    sources: root.querySelector('[data-role="sources"]'),
    output: root.querySelector('[data-role="output"]'),
    format: root.querySelector('[data-role="format"]'),
    level: root.querySelector('[data-role="level"]'),
    volumeSize: root.querySelector('[data-role="volumeSize"]'),
    mergeBase: root.querySelector('[data-role="mergeBase"]'),
    status: root.querySelector('[data-role="status"]'),
    result: root.querySelector('[data-role="result"]'),
    help: root.querySelector('[data-role="help"]'),
  };

  function setStatus(text, kind = '') {
    el.status.textContent = text;
    el.status.className = `workspace-panel-hint ${kind}`;
  }

  function collectArgs() {
    return {
      sources: el.sources.value,
      output: el.output.value.trim(),
      format: el.format.value,
      level: el.level.value,
      volumeSize: el.volumeSize.value.trim(),
    };
  }

  function appendSource(path) {
    if (!path) return;
    const cur = el.sources.value.replace(/\s+$/, '');
    el.sources.value = cur ? `${cur}\n${path}` : path;
    el.sources.scrollTop = el.sources.scrollHeight;
  }

  function fmtBytes(n) {
    const num = Number(n || 0);
    if (!num) return '0 B';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let i = 0;
    let v = num;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i += 1; }
    return `${v.toFixed(i ? 1 : 0)} ${units[i]}`;
  }

  function renderCompress(r) {
    if (!r.ok) {
      setStatus('压缩失败', 'error');
      el.result.innerHTML = `<div class="compress-error">${escapeHtml(r.error || '未知错误')}</div>`;
      return;
    }
    setStatus(r.split ? `已分成 ${r.partCount ?? '?'} 个分卷` : '压缩成功', 'success');
    const stats = [
      { label: '格式', value: r.format || '—' },
      { label: '来源', value: `${r.sourceCount ?? '—'} 项` },
      { label: '压缩包大小', value: fmtBytes(r.archiveBytes) },
    ];
    if (r.split) stats.push({ label: '分卷数', value: `${r.partCount ?? '—'} 个` });
    const partsHtml = r.split && (r.parts || []).length
      ? `<details class="compress-parts"><summary>${r.parts.length} 个分卷文件</summary><pre>${escapeHtml(r.parts.join('\n'))}</pre></details>`
      : '';
    el.result.innerHTML = `
      <div class="import-stats">${stats.map((s) =>
        `<div class="import-stat"><span class="import-stat-label">${escapeHtml(s.label)}</span><strong>${escapeHtml(s.value)}</strong></div>`
      ).join('')}</div>
      <div class="compress-path"><span>输出</span><code>${escapeHtml(r.output || '')}</code></div>
      <div class="compress-message">${escapeHtml(r.message || '')}</div>
      ${partsHtml}`;
    if (r.split && r.output) el.mergeBase.value = r.output;
  }

  function renderMerge(r) {
    if (!r.ok) {
      setStatus('合并失败', 'error');
      el.result.innerHTML = `<div class="compress-error">${escapeHtml(r.error || '未知错误')}</div>`;
      return;
    }
    setStatus(`已合并 ${r.partCount ?? '?'} 个分卷`, 'success');
    el.result.innerHTML = `
      <div class="import-stats"><div class="import-stat import-stat-success">
        <span class="import-stat-label">合并后大小</span><strong>${fmtBytes(r.bytes)}</strong>
      </div></div>
      <div class="compress-path"><span>输出</span><code>${escapeHtml(r.output || '')}</code></div>
      <div class="compress-message">${escapeHtml(r.message || '')}</div>`;
  }

  async function doCompress() {
    if (!el.sources.value.trim()) {
      notify('请先添加要压缩的文件或文件夹');
      return;
    }
    setStatus('压缩中…');
    try {
      const r = await callAction(invokeTool, tool.key, 'compress', collectArgs());
      renderCompress(r);
    } catch (e) {
      setStatus('压缩失败', 'error');
      el.result.innerHTML = `<div class="compress-error">${escapeHtml(e)}</div>`;
    }
  }

  async function doMerge() {
    const base = el.mergeBase.value.trim();
    if (!base) {
      notify('请填写第一个分卷路径或基本文件名');
      return;
    }
    setStatus('合并中…');
    try {
      const r = await callAction(invokeTool, tool.key, 'merge', { base });
      renderMerge(r);
    } catch (e) {
      setStatus('合并失败', 'error');
      el.result.innerHTML = `<div class="compress-error">${escapeHtml(e)}</div>`;
    }
  }

  async function showHelp() {
    el.help.classList.remove('hidden');
    el.help.innerHTML = '<div class="workspace-panel-hint">加载中…</div>';
    try {
      const r = await callAction(invokeTool, tool.key, 'help', {});
      el.help.innerHTML = `
        <div class="compress-help-section"><h3>步骤</h3><ol>${(r.steps || []).map((s) => `<li>${escapeHtml(s)}</li>`).join('')}</ol></div>
        <div class="compress-help-section"><h3>格式</h3><ul>${(r.formats || []).map((f) => `<li>${escapeHtml(f.label)}：<code>${escapeHtml(f.value)}</code></li>`).join('')}</ul></div>
        <div class="compress-help-section"><h3>规则</h3><ul>${(r.rules || []).map((s) => `<li>${escapeHtml(s)}</li>`).join('')}</ul></div>
        <pre>${escapeHtml(JSON.stringify(r.example || {}, null, 2))}</pre>`;
      el.help.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    } catch (e) {
      el.help.innerHTML = `<div class="compress-error">${escapeHtml(e)}</div>`;
    }
  }

  async function pickOutput() {
    const current = el.output.value.trim();
    let defaultName = '';
    let defaultDir = '';
    if (current) {
      const norm = current.replace(/\\/g, '/');
      const i = norm.lastIndexOf('/');
      defaultName = norm.slice(i + 1);
      defaultDir = norm.slice(0, i);
    }
    try {
      const path = await pickExportFile(defaultName, defaultDir);
      if (path) el.output.value = path;
    } catch (e) {
      notify('选择位置失败：' + e);
    }
  }

  root.addEventListener('click', async (e) => {
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (!act) return;
    if (act === 'add-file') {
      try { appendSource(await pickTextFile('选择要压缩的文件')); } catch (err) { notify('选择文件失败：' + err); }
    } else if (act === 'add-dir') {
      try { appendSource(await pickExportDir('选择要压缩的文件夹')); } catch (err) { notify('选择文件夹失败：' + err); }
    } else if (act === 'clear-sources') {
      el.sources.value = '';
    } else if (act === 'pick-output') {
      await pickOutput();
    } else if (act === 'compress') {
      await doCompress();
    } else if (act === 'merge') {
      await doMerge();
    } else if (act === 'help') {
      await showHelp();
    }
  });

  return { root };
}
