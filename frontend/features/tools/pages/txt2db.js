// 专属页面：文本导入数据库。分区展示连接、文件与列、导入策略、结果明细。
import { escapeHtml, callAction, pageHeader } from './common.js';
import { pickTextFile } from '../api.js';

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
    return `<label class="workspace-check"><input type="checkbox" data-field="${escapeHtml(field.key)}" ${field.default === 'true' ? 'checked' : ''}/> 是</label>`;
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
  const importDefaults = defaultsFor(tool, 'import_skip');
  const driverField = fieldInput({ key: 'driver', type: 'text', default: importDefaults.driver || 'mysql', placeholder: 'mysql / oracle / 自定义' });
  const hostField = fieldInput({ key: 'host', type: 'text', default: importDefaults.host || '127.0.0.1', placeholder: '127.0.0.1' });
  const portField = fieldInput({ key: 'port', type: 'text', default: importDefaults.port || '', placeholder: 'MySQL 3306 / Oracle 1521' });
  const userField = fieldInput({ key: 'user', type: 'text', default: importDefaults.user || '', placeholder: '如 root / scott' });
  const passwordField = fieldInput({ key: 'password', type: 'password', default: importDefaults.password || '', placeholder: '数据库密码' });
  const databaseField = fieldInput({ key: 'database', type: 'text', default: importDefaults.database || '', placeholder: 'MySQL 库名 / Oracle 服务名' });
  const connectField = fieldInput({ key: 'connectString', type: 'text', default: importDefaults.connectString || '', placeholder: 'Oracle TNS 或自定义连接串（可选）' });
  const extraField = fieldInput({ key: 'extraConfig', type: 'textarea', default: importDefaults.extraConfig || '{}', placeholder: '{}' });
  const fileField = fieldInput({ key: 'file', type: 'text', default: '', placeholder: '选择或输入 txt 文件路径' });
  const tableField = fieldInput({ key: 'table', type: 'text', default: '', placeholder: '如 user_info' });
  const columnsField = fieldInput({ key: 'columns', type: 'text', default: '', placeholder: '如 id,name,age' });
  const delimiterField = fieldInput({ key: 'delimiter', type: 'text', default: importDefaults.delimiter || '|+|', placeholder: '分隔符' });

  return `${pageHeader({ icon: tool.icon, name: tool.name, description: tool.description })}
    <div class="workspace-page-body import-page">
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
          <div class="import-field">
            <label>文件编码</label>
            ${fieldInput({ key: 'encoding', type: 'select', default: importDefaults.encoding || 'utf-8', options: [
              { label: 'UTF-8', value: 'utf-8' }, { label: 'GBK / GB2312', value: 'gbk' },
            ] })}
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

      <section class="workspace-panel import-mapping-panel">
        <div class="workspace-panel-head">
          <h2>② 文件与列映射</h2>
          <span class="workspace-panel-hint">每行一条数据，字段与列一一对应</span>
        </div>
        <div class="import-grid">
          <div class="import-field import-field-wide">
            <label>文本文件路径</label>
            <div class="import-inline">${fileField}
              <button class="btn btn-secondary btn-sm" data-act="pick-file">选择文件</button>
            </div>
          </div>
          <div class="import-field"><label>目标表名</label>${tableField}</div>
          <div class="import-field"><label>列名（逗号分隔）</label>${columnsField}</div>
          <div class="import-field"><label>字段分隔符</label>${delimiterField}</div>
          <div class="import-field">
            <label>跳过第一行表头</label>
            ${fieldInput({ key: 'skipHeader', type: 'checkbox', default: importDefaults.skipHeader || 'false' })}
          </div>
        </div>
      </section>

      <section class="workspace-panel import-action-panel">
        <div class="workspace-panel-head">
          <h2>③ 执行导入</h2>
          <span class="workspace-panel-hint">按字段映射逐行插入目标表</span>
        </div>
        <div class="import-actions">
          <button class="btn btn-primary import-run-btn" data-act="import_rollback">导入（遇错回滚）<small>任一行失败，整批撤销</small></button>
          <button class="btn btn-secondary import-run-btn" data-act="import_skip">导入（跳过错误行）<small>记录失败明细，其余继续</small></button>
          <button class="btn btn-secondary btn-sm" data-act="help">使用说明</button>
        </div>
      </section>

      <section class="workspace-panel import-result-panel">
        <div class="workspace-panel-head">
          <h2>④ 导入结果</h2>
          <span class="workspace-panel-hint" data-role="result-status">尚未导入</span>
        </div>
        <div class="import-stats" data-role="stats">
          <div class="import-stat"><span class="import-stat-label">成功</span><strong>—</strong></div>
          <div class="import-stat"><span class="import-stat-label">失败</span><strong>—</strong></div>
          <div class="import-stat"><span class="import-stat-label">策略</span><strong>—</strong></div>
        </div>
        <div class="import-failures" data-role="failures"></div>
        <div class="import-help hidden" data-role="help"></div>
      </section>
    </div>`;
}

export function createTxt2dbPage({ tool, invokeTool, notify }) {
  const root = document.createElement('section');
  root.className = 'view workspace-page hidden';
  root.id = 'workspacePageTxt2db';
  root.innerHTML = template(tool);

  const el = {
    drivers: root.querySelector('[data-role="drivers"]'),
    connection: root.querySelector('[data-role="connection"]'),
    resultStatus: root.querySelector('[data-role="result-status"]'),
    stats: root.querySelector('[data-role="stats"]'),
    failures: root.querySelector('[data-role="failures"]'),
    help: root.querySelector('[data-role="help"]'),
  };

  function args() {
    const payload = {};
    root.querySelectorAll('[data-field]').forEach((node) => {
      payload[node.dataset.field] = node.type === 'checkbox' ? node.checked : node.value;
    });
    return payload;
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

  function renderResult(result) {
    if (!result.ok) {
      el.resultStatus.textContent = '导入失败';
      el.resultStatus.className = 'workspace-panel-hint error';
      el.stats.innerHTML = `<div class="import-stat import-stat-error"><span class="import-stat-label">错误</span><strong>失败</strong></div>`;
      el.failures.innerHTML = `<div class="sql-error">${escapeHtml(result.error || '未知错误')}</div>`;
      return;
    }
    el.resultStatus.textContent = '导入完成';
    el.resultStatus.className = 'workspace-panel-hint success';
    el.stats.innerHTML = `
      <div class="import-stat"><span class="import-stat-label">成功</span><strong>${escapeHtml(result.imported ?? 0)}</strong></div>
      <div class="import-stat ${result.failed ? 'import-stat-warn' : ''}"><span class="import-stat-label">失败</span><strong>${escapeHtml(result.failed ?? 0)}</strong></div>
      <div class="import-stat"><span class="import-stat-label">策略</span><strong>${result.mode === 'skip' ? '跳过错误' : '遇错回滚'}</strong></div>
      <div class="import-stat"><span class="import-stat-label">目标表</span><strong>${escapeHtml(result.table || '')}</strong></div>`;
    const failures = result.failures || [];
    el.failures.innerHTML = failures.length
      ? `<div class="import-failures-title">失败明细（${failures.length}）</div>
         <table class="import-failure-table"><thead><tr><th>行号</th><th>原因</th></tr></thead><tbody>
         ${failures.map((f) => `<tr><td>${escapeHtml(f.line ?? '—')}</td><td>${escapeHtml(f.error || '')}</td></tr>`).join('')}
         </tbody></table>`
      : '<div class="import-success-note">✓ 全部行导入成功，没有失败记录。</div>';
  }

  async function run(action) {
    const payload = args();
    if (!payload.file?.trim()) { notify('请选择 txt 文件'); return; }
    if (!payload.table?.trim()) { notify('请填写目标表名'); return; }
    if (!payload.columns?.trim()) { notify('请填写列名（逗号分隔）'); return; }
    el.resultStatus.textContent = '导入中…';
    el.resultStatus.className = 'workspace-panel-hint';
    try {
      const result = await callAction(invokeTool, tool.key, action, payload);
      renderResult(result);
      if (!result.ok) notify('导入失败：' + (result.error || '未知错误'));
      else notify(`导入完成：成功 ${result.imported ?? 0} 行，失败 ${result.failed ?? 0} 行`);
    } catch (e) {
      renderResult({ ok: false, error: String(e) });
      notify('导入失败：' + e);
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
        <p class="workspace-panel-hint">文件内容示例：${escapeHtml(result.fileExample || '')}</p>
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
    else if (act === 'pick-file') {
      try {
        const path = await pickTextFile('选择要导入的文本文件');
        if (path) root.querySelector('[data-field="file"]').value = path;
      } catch (err) { notify('选择文件失败：' + err); }
    } else if (act === 'import_rollback' || act === 'import_skip') await run(act);
    else if (act === 'help') await showHelp();
  });

  return { root };
}
