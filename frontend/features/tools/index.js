// 小工具组件包：视图模板、状态与交互都收敛在本目录内维护。
// 后端仍使用 plugin_* 命令与插件 ABI，前端统一对用户呈现为“小工具”。
import {
  getToolDir,
  listTools,
  invokeTool,
  setToolEnabled,
  removeTool,
  installTool,
  openToolsDir,
  pickTextFile,
} from './api.js';
import { hasDedicatedPage, createDedicatedPage } from './pages/index.js';

const EMPTY_OUTPUT = '尚未调用工具动作。';

function escapeHtml(value = '') {
  return String(value).replace(/[&<>"']/g, (c) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[c]));
}

// 插件动作若声明了 fields，则渲染专属表单；否则沿用旧的 JSON 参数输入框。
function hasSchema(tool) {
  return (tool.actions || []).some((action) => (action.fields || []).length > 0);
}

function renderField(field, formId) {
  const key = escapeHtml(field.key || '');
  const label = escapeHtml(field.label || field.key || '');
  const value = escapeHtml(field.default || '');
  const placeholder = escapeHtml(field.placeholder || '');
  const help = field.help
    ? `<div class="tool-field-help">${escapeHtml(field.help)}</div>`
    : '';
  const type = String(field.type || 'text').toLowerCase();

  let control;
  if (type === 'textarea') {
    control = `<textarea class="tool-control" data-field="${key}" rows="3" placeholder="${placeholder}" spellcheck="false">${value}</textarea>`;
  } else if (type === 'select') {
    const options = (field.options || []).map((opt) => {
      const selected = opt.value === field.default ? ' selected' : '';
      return `<option value="${escapeHtml(opt.value)}"${selected}>${escapeHtml(opt.label)}</option>`;
    }).join('');
    control = `<select class="tool-control" data-field="${key}">${options}</select>`;
  } else if (type === 'checkbox') {
    const checked = field.default === 'true' ? ' checked' : '';
    control = `<label class="tool-check"><input type="checkbox" data-field="${key}"${checked}/> 是</label>`;
  } else if (type === 'password') {
    control = `<input class="tool-control" type="password" data-field="${key}" value="${value}" placeholder="${placeholder}" autocomplete="off" spellcheck="false"/>`;
  } else if (type === 'file') {
    control = `<div class="tool-file-row">
      <input class="tool-control" type="text" data-field="${key}" value="${value}" placeholder="${placeholder}" spellcheck="false"/>
      <button type="button" class="tool-pick-btn" data-pick-field="${key}" data-form="${escapeHtml(formId)}">选择文件</button>
    </div>`;
  } else {
    control = `<input class="tool-control" type="text" data-field="${key}" value="${value}" placeholder="${placeholder}" spellcheck="false"/>`;
  }

  return `<div class="tool-field"><span class="tool-field-label">${label}</span>${control}${help}</div>`;
}

function viewTemplate() {
  return `
    <section class="view hidden" id="view-tools" aria-label="小工具">
      <header class="view-header">
        <div>
          <h1>小工具</h1>
          <p class="subtitle">管理已安装的小工具 · 可启用、停用并调用工具动作</p>
        </div>
        <div class="header-actions">
          <button class="btn btn-secondary btn-sm" data-role="open-dir" title="打开小工具目录"><svg class="ico"><use href="#i-folder"/></svg> 打开目录</button>
          <button class="btn btn-secondary btn-sm" data-role="refresh" title="重新扫描小工具目录"><svg class="ico"><use href="#i-grid"/></svg> 刷新</button>
          <button class="btn btn-primary" data-role="install"><svg class="ico"><use href="#i-plus"/></svg> 安装小工具</button>
        </div>
      </header>
      <div class="tool-dir-hint" data-role="dir-hint"></div>
      <div class="tools" data-role="list"></div>
      <div class="tool-output">
        <div class="tool-output-head">
          <span>调用结果</span>
          <button class="tool-output-clear" data-role="clear-output">清空</button>
        </div>
        <pre data-role="output">${EMPTY_OUTPUT}</pre>
      </div>
    </section>`;
}

export function createToolsView({ toast, askConfirm } = {}) {
  const host = document.getElementById('mainContent');
  if (!host) throw new Error('小工具组件需要 #mainContent 挂载点');

  host.insertAdjacentHTML('beforeend', viewTemplate());

  const root = document.getElementById('view-tools');
  const workspace = document.createElement('div');
  workspace.className = 'tool-workspace hidden';
  workspace.id = 'toolWorkspace';
  host.appendChild(workspace);

  const el = {
    dirHint: root.querySelector('[data-role="dir-hint"]'),
    list: root.querySelector('[data-role="list"]'),
    output: root.querySelector('[data-role="output"]'),
    clearOutput: root.querySelector('[data-role="clear-output"]'),
    openDir: root.querySelector('[data-role="open-dir"]'),
    refresh: root.querySelector('[data-role="refresh"]'),
    install: root.querySelector('[data-role="install"]'),
  };

  let tools = [];
  let activePage = null;

  function notify(message) {
    if (typeof toast === 'function') toast(message);
  }

  function requestConfirm(text, action) {
    if (typeof askConfirm === 'function') askConfirm(text, action);
  }

  function setOutput(title, text) {
    const time = new Date().toLocaleTimeString('zh-CN', { hour12: false });
    let body = String(text ?? '');
    try { body = JSON.stringify(JSON.parse(body), null, 2); } catch (_) { /* 非 JSON 原样显示 */ }
    el.output.textContent = `[${time}] ${title}\n${body}`;
  }

  function closePage() {
    if (!activePage) return;
    workspace.replaceChildren();
    workspace.classList.add('hidden');
    activePage = null;
    root.classList.remove('hidden');
  }

  function openPage(tool) {
    const page = createDedicatedPage({ tool, invokeTool, notify });
    if (!page) return;
    activePage = page;
    root.classList.add('hidden');
    workspace.replaceChildren(page.root);
    workspace.classList.remove('hidden');
    page.root.classList.remove('hidden');
    page.root.addEventListener('click', (e) => {
      if (e.target.closest('[data-page-back]')) closePage();
    });
  }

  async function loadDirHint() {
    try {
      const dir = await getToolDir();
      el.dirHint.innerHTML = `小工具目录：<code>${escapeHtml(dir)}</code>　把 Rust 编译的动态库放进去后点「刷新」即可加载。`;
    } catch (e) {
      el.dirHint.textContent = '小工具目录读取失败：' + e;
    }
  }

  function renderTools() {
    if (!tools.length) {
      el.list.innerHTML = `<div class="tool-empty">
        <div class="empty-icon">🧩</div>
        还没有小工具。可点击右上角「安装小工具」选择 Rust 编译的 dll，<br>
        或把动态库放入小工具目录后点「刷新」。工具需导出 info / invoke / free 接口（apiVersion = 1）。
      </div>`;
      return;
    }

    el.list.innerHTML = tools.map((tool, toolIndex) => {
      const key = escapeHtml(tool.key);
      const status = !tool.loaded
        ? '<span class="tool-status error">加载失败</span>'
        : tool.enabled
          ? '<span class="tool-status on">已启用</span>'
          : '<span class="tool-status off">已停用</span>';
      const canRun = tool.enabled && tool.loaded;
      const schemaMode = hasSchema(tool);
      const actions = (tool.actions || []).map((action, actionIndex) => {
        const formId = `${toolIndex}-${actionIndex}`;
        const button = `<button class="tool-action-btn" data-tool-action="${escapeHtml(action.id)}" data-key="${key}" ${schemaMode ? `data-form="${formId}"` : ''} title="${escapeHtml(action.description || action.name)}" ${canRun ? '' : 'disabled'}>${escapeHtml(action.name)}</button>`;
        if (!schemaMode) return button;
        const fields = action.fields || [];
        const formFields = fields.length
          ? fields.map((field) => renderField(field, formId)).join('')
          : `<div class="tool-field"><span class="tool-field-label">参数 JSON</span><input class="tool-control" data-field="__json" value="{}" placeholder='参数 JSON，如 {"x":1}' spellcheck="false"/></div>`;
        return `<div class="tool-action-block" data-form="${formId}">
          <div class="tool-action-buttons">${button}</div>
          <div class="tool-fields">${formFields}</div>
        </div>`;
      }).join('') || '<span class="tool-no-action">无可用动作</span>';
      const sharedInput = schemaMode
        ? ''
        : `<input class="tool-args" data-key="${key}" value="{}" placeholder='参数 JSON，如 {"x":1}' spellcheck="false" />`;
      return `
        <article class="tool-card ${tool.enabled ? '' : 'disabled'}">
          <div class="tool-icon">${escapeHtml(tool.icon || '🧩')}</div>
          <div class="tool-body">
            <div class="tool-head">
              <div class="tool-name" title="${escapeHtml(tool.name)}">${escapeHtml(tool.name)}</div>
              ${status}
            </div>
            <div class="tool-meta">v${escapeHtml(tool.version || '—')} · ${escapeHtml(tool.author || '未知作者')} · ${escapeHtml(tool.fileName)}</div>
            <div class="tool-desc">${escapeHtml(tool.description || '暂无说明')}</div>
            ${tool.error ? `<div class="tool-error">${escapeHtml(tool.error)}</div>` : ''}
            ${hasDedicatedPage(tool) && canRun
              ? `<div class="tool-open-row"><button class="tool-open-btn" data-open-tool="${key}">使用 <span>→</span></button></div>`
              : ''}
            <div class="tool-action-row ${schemaMode ? 'schema-mode' : ''} ${hasDedicatedPage(tool) && canRun ? 'collapsed' : ''}">
              ${sharedInput}${actions}
            </div>
          </div>
          <div class="tool-card-actions">
            <button class="tool-mini-btn" data-toggle="${key}">${tool.enabled ? '停用' : '启用'}</button>
            <button class="tool-mini-btn danger" data-remove="${key}">移除</button>
          </div>
        </article>`;
    }).join('');
  }

  async function loadTools() {
    try {
      tools = await listTools();
      renderTools();
      return tools.length;
    } catch (e) {
      notify('加载小工具列表失败：' + e);
      return 0;
    }
  }

  async function callTool(key, action, formId) {
    let args;
    if (formId != null) {
      const form = el.list.querySelector(`.tool-action-block[data-form="${formId}"]`);
      if (!form) return;
      const payload = {};
      form.querySelectorAll('[data-field]').forEach((node) => {
        payload[node.dataset.field] = node.type === 'checkbox' ? node.checked : node.value;
      });
      args = Object.prototype.hasOwnProperty.call(payload, '__json')
        ? (payload.__json || '{}')
        : JSON.stringify(payload);
    } else {
      const input = Array.from(el.list.querySelectorAll('.tool-args')).find((node) => node.dataset.key === key);
      args = input?.value || '{}';
    }
    try {
      const result = await invokeTool(key, action, args);
      const tool = tools.find((item) => item.key === key);
      setOutput(`${tool?.name || key} → ${action}`, result);
    } catch (e) {
      setOutput(`${key} → ${action} 失败`, String(e));
      notify('工具调用失败：' + e);
    }
  }

  function bindEvents() {
    el.list.addEventListener('click', async (e) => {
      const pickBtn = e.target.closest('[data-pick-field]');
      if (pickBtn) {
        const form = el.list.querySelector(`.tool-action-block[data-form="${pickBtn.dataset.form}"]`);
        const input = form?.querySelector(`[data-field="${pickBtn.dataset.pickField}"]`);
        try {
          const path = await pickTextFile('选择要导入的文本文件');
          if (path && input) {
            input.value = path;
            input.dispatchEvent(new Event('change', { bubbles: true }));
          }
        } catch (err) {
          notify('选择文件失败：' + err);
        }
        return;
      }

      const openBtn = e.target.closest('[data-open-tool]');
      if (openBtn) {
        const tool = tools.find((item) => item.key === openBtn.dataset.openTool);
        if (tool) openPage(tool);
        return;
      }

      const actionBtn = e.target.closest('[data-tool-action]');
      if (actionBtn) {
        await callTool(actionBtn.dataset.key, actionBtn.dataset.toolAction, actionBtn.dataset.form);
        return;
      }

      const toggleBtn = e.target.closest('[data-toggle]');
      if (toggleBtn) {
        const key = toggleBtn.dataset.toggle;
        const tool = tools.find((item) => item.key === key);
        if (!tool) return;
        try {
          await setToolEnabled(key, !tool.enabled);
          await loadTools();
          notify(tool.enabled ? `已停用「${tool.name}」` : `已启用「${tool.name}」`);
        } catch (err) {
          notify('设置工具状态失败：' + err);
        }
        return;
      }

      const removeBtn = e.target.closest('[data-remove]');
      if (removeBtn) {
        const key = removeBtn.dataset.remove;
        const tool = tools.find((item) => item.key === key);
        if (!tool) return;
        requestConfirm(`确定移除小工具「${tool.name}」吗？动态库会移到 plugins/.trash，可手动恢复。`, async () => {
          try {
            await removeTool(key);
            await loadTools();
            notify(`已移除「${tool.name}」`);
          } catch (err) {
            notify('移除工具失败：' + err);
          }
        });
      }
    });

    el.install.addEventListener('click', async () => {
      try {
        const path = await installTool();
        if (path) {
          notify('已安装小工具：' + path);
          await loadTools();
        }
      } catch (e) {
        notify('安装小工具失败：' + e);
      }
    });

    el.refresh.addEventListener('click', async () => {
      const count = await loadTools();
      notify(`已扫描到 ${count} 个小工具`);
    });

    el.openDir.addEventListener('click', () => {
      openToolsDir().catch((e) => notify('打开小工具目录失败：' + e));
    });

    el.clearOutput.addEventListener('click', () => {
      el.output.textContent = EMPTY_OUTPUT;
    });
  }

  bindEvents();

  return {
    setActive(active) {
      root.classList.toggle('hidden', !active);
      if (!active) closePage();
    },
    loadDirHint,
    reload: loadTools,
  };
}
