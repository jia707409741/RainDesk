// 专属页面：数据库导出文本。分区展示连接、SQL 与导出设置、执行、结果与预览。
import { invoke } from '@tauri-apps/api/core';
import { escapeHtml, callAction, pageHeader } from './common.js';
import { pickExportDir, pickExportFile } from '../api.js';

function defaultsFor(tool, actionId) {
  const action = (tool.actions || []).find((a) => a.id === actionId);
  const out = {};
  (action?.fields || []).forEach((f) => { out[f.key] = f.default ?? ''; });
  return out;
}

function fieldInput(field) {
  const value = escapeHtml(field.default ?? '');
  const placeholder = escapeHtml(field.placeholder ?? '');
  if (field.type === 'textarea') {
    return `<textarea class="workspace-input workspace-textarea" data-field="${escapeHtml(field.key)}" spellcheck="false" placeholder="${placeholder}">${value}</textarea>`;
  }
  if (field.type === 'checkbox') {
    const checked = field.default === true || field.default === 'true' ? 'checked' : '';
    return `<label class="workspace-check"><input type="checkbox" data-field="${escapeHtml(field.key)}" ${checked}/> 是</label>`;
  }
  if (field.type === 'password') {
    return `<input class="workspace-input" type="password" data-field="${escapeHtml(field.key)}" value="${value}" placeholder="${placeholder}" autocomplete="off" spellcheck="false"/>`;
  }
  if (field.type === 'select') {
    const options = (field.options || []).map((o) =>
      `<option value="${escapeHtml(o.value)}" ${o.value === field.default ? 'selected' : ''}>${escapeHtml(o.label)}</option>`).join('');
    return `<select class="workspace-input" data-field="${escapeHtml(field.key)}">${options}</select>`;
  }
  return `<input class="workspace-input" type="text" data-field="${escapeHtml(field.key)}" value="${value}" placeholder="${placeholder}" spellcheck="false"/>`;
}

function template(tool) {
  const defaults = defaultsFor(tool, 'export');
  const driverField = fieldInput({ key: 'driver', type: 'text', default: defaults.driver || 'mysql', placeholder: 'mysql / oracle / 自定义' });
  const hostField = fieldInput({ key: 'host', type: 'text', default: defaults.host || '127.0.0.1', placeholder: '127.0.0.1' });
  const portField = fieldInput({ key: 'port', type: 'text', default: defaults.port || '', placeholder: 'MySQL 3306 / Oracle 1521' });
  const userField = fieldInput({ key: 'user', type: 'text', default: defaults.user || '', placeholder: '如 root / scott' });
  const passwordField = fieldInput({ key: 'password', type: 'password', default: defaults.password || '', placeholder: '数据库密码' });
  const databaseField = fieldInput({ key: 'database', type: 'text', default: defaults.database || '', placeholder: 'MySQL 库名 / Oracle 服务名' });
  const connectField = fieldInput({ key: 'connectString', type: 'text', default: defaults.connectString || '', placeholder: 'Oracle TNS 或自定义连接串（可选）' });
  const extraField = fieldInput({ key: 'extraConfig', type: 'textarea', default: defaults.extraConfig || '{}', placeholder: '{}' });

  return `${pageHeader({ icon: tool.icon, name: tool.name, description: tool.description })}
    <div class="workspace-page-body import-page export-page">
      <section class="workspace-panel import-connection-panel">
        <div class="workspace-panel-head">
          <h2>① 数据库连接</h2>
          <div class="import-panel-head-actions">
            <span class="workspace-panel-hint">端口留空：MySQL 3306 / Oracle 1521</span>
            <button class="btn btn-secondary btn-sm" data-act="test">测试连接</button>
          </div>
        </div>
        <div class="import-grid">
          <div class="import-field">
            <label>数据库驱动</label>
            <div class="import-inline">${driverField}
              <button class="btn btn-secondary btn-sm" data-act="drivers">列出驱动</button>
            </div>
          </div>
          <div class="import-field"><label>主机 / IP</label>${hostField}</div>
          <div class="import-field"><label>端口</label>${portField}</div>
          <div class="import-field"><label>用户名</label>${userField}</div>
          <div class="import-field"><label>密码</label>${passwordField}</div>
          <div class="import-field"><label>数据库名 / Oracle 服务名</label>${databaseField}</div>
          <div class="import-field"><label>连接串（可选）</label>${connectField}</div>
          <div class="import-field import-field-wide">
            <label>附加配置（JSON，可选，自定义驱动）</label>${extraField}
          </div>
        </div>
        <div class="import-drivers hidden" data-role="drivers"></div>
        <div class="import-connection-status" data-role="connection"></div>
      </section>

      <section class="workspace-panel">
        <div class="workspace-panel-head">
          <h2>② SQL 与导出设置</h2>
          <span class="workspace-panel-hint">只执行 SELECT / WITH 等返回结果集的语句</span>
        </div>
        <div class="import-grid">
          <div class="import-field import-field-wide">
            <label>SQL 查询语句</label>
            <textarea class="workspace-input export-sql" data-field="sql" rows="7" spellcheck="false" placeholder="SELECT id, name, age FROM user_info ORDER BY id"></textarea>
          </div>
          <div class="import-field import-field-wide">
            <label>查询参数（JSON 数组，可选，对应 SQL 中的 ?）</label>
            ${fieldInput({ key: 'params', type: 'textarea', default: defaults.params || '[]', placeholder: '[] 或 ["18"]' })}
          </div>
          <div class="import-field"><label>字段分隔符</label>${fieldInput({ key: 'delimiter', type: 'text', default: defaults.delimiter || '|+|', placeholder: '默认 |+|' })}</div>
          <div class="import-field"><label>文件编码</label>${fieldInput({ key: 'encoding', type: 'select', default: defaults.encoding || 'utf-8', options: [
            { label: 'UTF-8', value: 'utf-8' }, { label: 'GBK / GB2312', value: 'gbk' },
          ] })}</div>
          <div class="import-field"><label>写入列名表头</label>${fieldInput({ key: 'withHeader', type: 'checkbox', default: true })}</div>
          <div class="import-field"><label>导出文件名</label>${fieldInput({ key: 'fileName', type: 'text', default: '', placeholder: '如 user_info.txt，留空自动生成' })}</div>
          <div class="import-field import-field-wide">
            <label>导出目录（可在设置里配置为默认）</label>
            <div class="import-inline">
              <input class="workspace-input" type="text" data-field="outputDir" value="" placeholder="留空则使用应用数据目录" spellcheck="false" data-role="output-dir"/>
              <button class="btn btn-secondary btn-sm" data-act="pick-dir">浏览…</button>
              <button class="btn btn-secondary btn-sm" data-act="save-dir" title="保存为以后导出的默认目录">保存为默认</button>
            </div>
          </div>
          <div class="import-field import-field-wide">
            <div class="import-inline">
              <button class="btn btn-secondary btn-sm" data-act="pick-file">选择保存文件</button>
              <span class="workspace-panel-hint" data-role="dir-hint">路径的目录可复用，文件名会自动填入上方</span>
            </div>
          </div>
        </div>
      </section>

      <section class="workspace-panel import-action-panel">
        <div class="workspace-panel-head">
          <h2>③ 执行导出</h2>
          <span class="workspace-panel-hint">查询结果按分隔符逐行写入文本文件</span>
        </div>
        <div class="import-actions">
          <button class="btn btn-primary import-run-btn" data-act="export">导出到文本<small>按当前 SQL 与设置生成文件</small></button>
          <button class="btn btn-secondary btn-sm" data-act="help">使用说明</button>
        </div>
      </section>

      <section class="workspace-panel import-result-panel">
        <div class="workspace-panel-head">
          <h2>④ 导出结果</h2>
          <span class="workspace-panel-hint" data-role="result-status">尚未导出</span>
        </div>
        <div class="import-stats" data-role="stats">
          <div class="import-stat"><span class="import-stat-label">行数</span><strong>—</strong></div>
          <div class="import-stat"><span class="import-stat-label">列数</span><strong>—</strong></div>
          <div class="import-stat"><span class="import-stat-label">大小</span><strong>—</strong></div>
        </div>
        <div class="export-file" data-role="file"></div>
        <div class="export-preview" data-role="preview"></div>
        <div class="import-help hidden" data-role="help"></div>
      </section>
    </div>`;
}

export function createDb2txtPage({ tool, invokeTool, notify }) {
  const root = document.createElement('section');
  root.className = 'view workspace-page hidden';
  root.id = 'workspacePageDb2txt';
  root.innerHTML = template(tool);

  const el = {
    drivers: root.querySelector('[data-role="drivers"]'),
    connection: root.querySelector('[data-role="connection"]'),
    resultStatus: root.querySelector('[data-role="result-status"]'),
    stats: root.querySelector('[data-role="stats"]'),
    file: root.querySelector('[data-role="file"]'),
    preview: root.querySelector('[data-role="preview"]'),
    help: root.querySelector('[data-role="help"]'),
    outputDir: root.querySelector('[data-role="output-dir"]'),
    dirHint: root.querySelector('[data-role="dir-hint"]'),
  };

  let store = null;

  function args() {
    const payload = {};
    root.querySelectorAll('[data-field]').forEach((node) => {
      payload[node.dataset.field] = node.type === 'checkbox' ? node.checked : node.value;
    });
    return payload;
  }

  async function loadSettings() {
    try {
      store = await invoke('get_store');
      el.outputDir.value = store.settings?.dbExportDir || '';
    } catch (e) {
      el.dirHint.textContent = '读取设置失败：' + e;
    }
    try {
      const dataDir = await invoke('get_data_dir');
      if (dataDir) el.outputDir.placeholder = `留空则使用应用数据目录（${dataDir}）`;
    } catch (_) { /* 仅影响占位提示 */ }
  }

  async function saveDefaultDir() {
    const dir = el.outputDir.value.trim();
    if (!dir) {
      notify('请先填写或浏览选择导出目录');
      return;
    }
    if (!store) {
      notify('设置尚未加载完成，请稍后再试');
      return;
    }
    try {
      const next = {
        ...store,
        settings: { ...(store.settings || {}), dbExportDir: dir },
      };
      await invoke('save_store', { store: next });
      store = next;
      notify(`已保存默认导出目录：${dir}`);
    } catch (e) {
      notify('保存默认导出目录失败：' + e);
    }
  }

  async function listDrivers() {
    try {
      const result = await callAction(invokeTool, tool.key, 'drivers', {});
      const list = result.drivers || [];
      el.drivers.classList.remove('hidden');
      el.drivers.innerHTML = `<div class="import-drivers-title">可用驱动（目录 ${escapeHtml(result.dir || '')}）</div>` +
        (list.length
          ? list.map((d) => `<span class="import-driver-tag" title="${escapeHtml(d.description || '')}">${escapeHtml(d.displayName || d.name)} <code>${escapeHtml(d.name)}</code></span>`).join('')
          : '<span class="workspace-panel-hint">未发现驱动，请检查 db-drivers 目录</span>');
    } catch (e) {
      notify('列出驱动失败：' + e);
    }
  }

  async function testConnection() {
    el.connection.textContent = '连接测试中…';
    try {
      const result = await callAction(invokeTool, tool.key, 'test', args());
      el.connection.className = `import-connection-status ${result.ok ? 'success' : 'error'}`;
      el.connection.textContent = result.ok ? `✓ ${result.message || '连接成功'}` : `✗ ${result.error || '连接失败'}`;
    } catch (e) {
      el.connection.className = 'import-connection-status error';
      el.connection.textContent = '连接测试失败：' + e;
    }
  }

  function formatBytes(bytes) {
    const n = Number(bytes) || 0;
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    return `${(n / 1024 / 1024).toFixed(2)} MB`;
  }

  function renderResult(result) {
    if (!result.ok) {
      el.resultStatus.textContent = '导出失败';
      el.resultStatus.className = 'workspace-panel-hint error';
      el.stats.innerHTML = `<div class="import-stat import-stat-error"><span class="import-stat-label">错误</span><strong>失败</strong></div>`;
      el.file.innerHTML = `<div class="sql-error">${escapeHtml(result.error || '未知错误')}</div>`;
      el.preview.innerHTML = '';
      return;
    }
    el.resultStatus.textContent = '导出完成';
    el.resultStatus.className = 'workspace-panel-hint success';
    el.stats.innerHTML = `
      <div class="import-stat import-stat-success"><span class="import-stat-label">行数</span><strong>${escapeHtml(result.rows ?? 0)}</strong></div>
      <div class="import-stat"><span class="import-stat-label">列数</span><strong>${escapeHtml(result.columns ?? 0)}</strong></div>
      <div class="import-stat"><span class="import-stat-label">文件大小</span><strong>${escapeHtml(formatBytes(result.bytes))}</strong></div>`;
    const risky = Number(result.riskyCells) || 0;
    el.file.innerHTML = `
      <div class="export-file-label">导出文件</div>
      <div class="export-file-path">${escapeHtml(result.file || '')}</div>
      ${risky ? `<div class="sql-warning">有 ${risky} 个字段值包含分隔符或换行，导出的文本将无法被「文本导入数据库」无损还原。</div>` : ''}`;
    const preview = result.preview || [];
    el.preview.innerHTML = preview.length
      ? `<div class="import-failures-title">内容预览（前 ${preview.length} 行）</div>
         <pre class="export-preview-code">${escapeHtml(preview.join('\n'))}</pre>`
      : '<div class="workspace-panel-hint">查询结果为空，已生成空文件。</div>';
  }

  async function run() {
    const payload = args();
    if (!payload.sql?.trim()) { notify('请填写 SQL 查询语句'); return; }
    if (!payload.delimiter?.trim()) { notify('字段分隔符不能为空'); return; }
    el.resultStatus.textContent = '导出中…';
    el.resultStatus.className = 'workspace-panel-hint';
    try {
      const result = await callAction(invokeTool, tool.key, 'export', payload);
      renderResult(result);
      if (!result.ok) notify('导出失败：' + (result.error || '未知错误'));
      else notify(`导出完成：${result.rows ?? 0} 行 → ${result.file || ''}`);
    } catch (e) {
      renderResult({ ok: false, error: String(e) });
      notify('导出失败：' + e);
    }
  }

  async function showHelp() {
    el.help.classList.remove('hidden');
    el.help.innerHTML = '<div class="workspace-panel-hint">加载中…</div>';
    try {
      const result = await callAction(invokeTool, tool.key, 'help', {});
      el.help.innerHTML = `
        <p>${escapeHtml(result.title || '')}</p>
        <ol>${(result.steps || []).map((s) => `<li>${escapeHtml(s)}</li>`).join('')}</ol>
        <pre>${escapeHtml(JSON.stringify(result.example, null, 2))}</pre>
        <p class="workspace-panel-hint">导出文件示例：${escapeHtml(result.fileExample || '')}</p>
        <ul>${(result.rules || []).map((r) => `<li>${escapeHtml(r)}</li>`).join('')}</ul>`;
      el.help.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    } catch (e) {
      el.help.innerHTML = `<div class="sql-error">${escapeHtml(e)}</div>`;
    }
  }

  root.addEventListener('click', async (e) => {
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (!act) return;
    if (act === 'drivers') await listDrivers();
    else if (act === 'test') await testConnection();
    else if (act === 'pick-dir') {
      try {
        const dir = await pickExportDir('选择默认导出目录');
        if (dir) el.outputDir.value = dir;
      } catch (err) { notify('选择目录失败：' + err); }
    } else if (act === 'save-dir') await saveDefaultDir();
    else if (act === 'pick-file') {
      try {
        const payload = args();
        const path = await pickExportFile(payload.fileName || 'export.txt', payload.outputDir || '');
        if (!path) return;
        const split = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
        if (split >= 0) {
          el.outputDir.value = path.slice(0, split);
          root.querySelector('[data-field="fileName"]').value = path.slice(split + 1);
        } else {
          root.querySelector('[data-field="fileName"]').value = path;
        }
      } catch (err) { notify('选择保存位置失败：' + err); }
    } else if (act === 'export') await run();
    else if (act === 'help') await showHelp();
  });

  loadSettings();

  return { root };
}
