// 专属页面：MyBatis SQL 还原。左侧输入日志，右侧展示还原 SQL 与多条语句明细。
import { escapeHtml, callAction, copyText, pageHeader } from './common.js';

const SAMPLE = `==>  Preparing: SELECT * FROM user WHERE id = ? AND name = ?
==> Parameters: 1(Integer), tom(String)
<==      Total: 1

==>  Preparing: UPDATE orders SET status = ? WHERE order_no = ?
==> Parameters: 2(Integer), 'ORD-2026-001'(String)
<==      Updates: 1`;

function template(tool) {
  return `${pageHeader({ icon: tool.icon, name: tool.name, description: tool.description })}
    <div class="workspace-page-body sql-page">
      <section class="workspace-panel sql-input-panel">
        <div class="workspace-panel-head">
          <h2>MyBatis 日志</h2>
          <span class="workspace-panel-hint">直接粘贴 Preparing / Parameters 日志</span>
        </div>
        <textarea class="workspace-code-input" data-role="log" spellcheck="false"
          placeholder="==>  Preparing: SELECT * FROM user WHERE id = ?&#10;==> Parameters: 1(Integer), tom(String)">${escapeHtml(SAMPLE)}</textarea>
        <div class="workspace-panel-actions">
          <button class="btn btn-secondary btn-sm" data-act="sample">填入示例</button>
          <button class="btn btn-secondary btn-sm" data-act="clear">清空</button>
          <span class="workspace-spacer"></span>
          <button class="btn btn-primary" data-act="restore">还原 SQL</button>
          <button class="btn btn-secondary btn-sm" data-act="help">使用说明</button>
        </div>
      </section>

      <section class="workspace-panel sql-output-panel">
        <div class="workspace-panel-head">
          <h2>还原结果</h2>
          <span class="workspace-panel-hint" data-role="status">尚未还原</span>
        </div>
        <div class="sql-primary" data-role="primary">
          <div class="sql-empty">点击「还原 SQL」后，这里显示第一条还原后的 SQL。</div>
        </div>
        <div class="sql-list" data-role="list"></div>
        <div class="sql-help hidden" data-role="help"></div>
      </section>
    </div>`;
}

export function createMybatisPage({ tool, invokeTool, notify }) {
  const root = document.createElement('section');
  root.className = 'view workspace-page hidden';
  root.id = 'workspacePageMybatis';
  root.innerHTML = template(tool);

  const el = {
    log: root.querySelector('[data-role="log"]'),
    status: root.querySelector('[data-role="status"]'),
    primary: root.querySelector('[data-role="primary"]'),
    list: root.querySelector('[data-role="list"]'),
    help: root.querySelector('[data-role="help"]'),
  };

  function setStatus(text, kind = '') {
    el.status.textContent = text;
    el.status.className = `workspace-panel-hint ${kind}`;
  }

  function renderStatements(statements = []) {
    if (!statements.length) {
      el.list.innerHTML = '';
      return;
    }
    el.list.innerHTML = `<div class="sql-list-title">全部语句（${statements.length}）</div>` + statements.map((item, i) => {
      const warning = item.warning
        ? `<div class="sql-warning">⚠ ${escapeHtml(item.warning)}</div>`
        : '';
      return `<article class="sql-statement">
        <div class="sql-statement-head">
          <span class="sql-statement-index">#${i + 1}</span>
          <span class="sql-statement-meta">占位符 ${escapeHtml(item.placeholderCount ?? '—')} · 参数 ${escapeHtml(item.parameterCount ?? '—')}</span>
          <button class="sql-copy" data-copy="${i}" title="复制这条 SQL">复制</button>
        </div>
        <pre class="sql-statement-code">${escapeHtml(item.sql || '')}</pre>
        <details class="sql-original"><summary>原始 SQL</summary><pre>${escapeHtml(item.originalSql || '')}</pre></details>
        ${warning}
      </article>`;
    }).join('');
  }

  async function restore() {
    const log = el.log.value;
    if (!log.trim()) {
      notify('请先粘贴 MyBatis 日志');
      return;
    }
    setStatus('还原中…');
    try {
      const result = await callAction(invokeTool, tool.key, 'restore', { log });
      if (!result.ok) {
        setStatus('还原失败', 'error');
        el.primary.innerHTML = `<div class="sql-error">${escapeHtml(result.error || '未知错误')}</div>`;
        el.list.innerHTML = '';
        return;
      }
      setStatus(`已还原 ${result.count ?? 1} 条`, 'success');
      const sql = result.sql || result.statements?.[0]?.sql || '';
      el.primary.innerHTML = `<div class="sql-primary-bar">
          <span>可执行 SQL</span>
          <button class="sql-copy" data-copy="primary">复制</button>
        </div>
        <pre class="sql-primary-code">${escapeHtml(sql)}</pre>`;
      el.primary.dataset.sql = sql;
      renderStatements(result.statements || []);
      const warnings = result.warnings || [];
      if (warnings.length) {
        setStatus(`已还原 ${result.count ?? 1} 条 · ${warnings.length} 条警告`, 'warn');
      }
    } catch (e) {
      setStatus('还原失败', 'error');
      el.primary.innerHTML = `<div class="sql-error">${escapeHtml(e)}</div>`;
    }
  }

  async function showHelp() {
    el.help.classList.remove('hidden');
    el.help.innerHTML = '<div class="sql-help-loading">加载中…</div>';
    try {
      const result = await callAction(invokeTool, tool.key, 'help', {});
      el.help.innerHTML = `
        <p>${escapeHtml(result.message || '')}</p>
        <pre>${escapeHtml(JSON.stringify({ example: result.example, alternative: result.alternative }, null, 2))}</pre>
        <ul>${(result.rules || []).map((r) => `<li>${escapeHtml(r)}</li>`).join('')}</ul>`;
      el.help.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    } catch (e) {
      el.help.innerHTML = `<div class="sql-error">${escapeHtml(e)}</div>`;
    }
  }

  root.addEventListener('click', async (e) => {
    const copyBtn = e.target.closest('[data-copy]');
    if (copyBtn) {
      const index = copyBtn.dataset.copy;
      const text = index === 'primary'
        ? (el.primary.dataset.sql || '')
        : (el.list.querySelectorAll('.sql-statement-code')[Number(index)]?.textContent || '');
      const ok = await copyText(text);
      notify(ok ? '已复制到剪贴板' : '复制失败，请手动选择文本');
      return;
    }
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (act === 'restore') await restore();
    else if (act === 'sample') { el.log.value = SAMPLE; setStatus('尚未还原'); }
    else if (act === 'clear') { el.log.value = ''; el.primary.innerHTML = '<div class="sql-empty">已清空，粘贴日志后点「还原 SQL」。</div>'; el.list.innerHTML = ''; setStatus('尚未还原'); }
    else if (act === 'help') await showHelp();
  });

  return { root };
}
