//! 远程访问配置弹层（页面侧）
//!
//! 由壳注入到每个文档，菜单「工具 → 远程配置…」通过
//! `window.__dshxRemoteSettings.open({...})` 打开，提交走
//! `window.ipc.postMessage('dshx:remote:save ' + json)`，壳校验落盘后回
//! `window.__dshxRemoteSettings.result({ok, error})`。
//!
//! 三个必须守住的点：
//! - **Shadow DOM**：宿主页面是 DSH 的 React 应用，全局样式表里什么都有；
//!   不隔离的话卡片会被页面 CSS 改样（实测按钮会被拉成 100% 宽）。
//! - **只在打开时挂载**：平时 `display:none` 且 `pointer-events:none`，
//!   否则整页都点不动。
//! - **不碰页面的历史与焦点栈**：关闭时把焦点还给原来的元素，不 pushState。

(() => {
  if (window.__dshxRemoteSettings) return;

  const HOST_ID = 'dshx-remote-settings-host';
  const Z = 2147483000; // 页面里最高的那层（DSH 自己的对话框在 1000 量级）

  let host = null;      // 外层 <div>（挂在 documentElement 上）
  let root = null;      // shadow root
  let els = null;       // 复用的节点引用
  let lastFocus = null;
  let cfg = {};         // 最近一次 open() 的入参

  const FONT = '-apple-system,BlinkMacSystemFont,"SF Pro Text","PingFang SC","Hiragino Sans GB","Microsoft YaHei",Helvetica,Arial,sans-serif';

  const CSS = `
    :host { all: initial; }
    .wrap {
      position: fixed; inset: 0; z-index: ${Z};
      display: flex; align-items: center; justify-content: center;
      font-family: ${FONT}; -webkit-font-smoothing: antialiased;
      background: rgb(0 0 0 / 28%);
      backdrop-filter: blur(2px);
      animation: fade .12s ease-out;
    }
    @keyframes fade { from { opacity: 0 } to { opacity: 1 } }
    @media (prefers-color-scheme: dark) { .wrap { background: rgb(0 0 0 / 46%) } }

    .card {
      width: 460px; max-width: calc(100vw - 40px); max-height: calc(100vh - 60px);
      overflow: auto; box-sizing: border-box;
      padding: 20px 22px 16px; border-radius: 12px;
      background: #fff; color: #0f1115;
      box-shadow: 0 20px 60px rgb(0 0 0 / 24%), 0 0 0 .5px rgb(0 0 0 / 12%);
      animation: pop .14s ease-out;
    }
    @keyframes pop { from { transform: scale(.98); opacity: 0 } to { transform: none; opacity: 1 } }
    @media (prefers-color-scheme: dark) {
      .card { background: #1c1c1e; color: #f9fafb; box-shadow: 0 20px 60px rgb(0 0 0 / 60%), 0 0 0 .5px rgb(255 255 255 / 14%) }
    }

    h1 { margin: 0 0 4px; font-size: 15px; line-height: 22px; font-weight: 600 }
    .sub { margin: 0 0 16px; font-size: 12px; line-height: 18px; color: #81858c }
    @media (prefers-color-scheme: dark) { .sub { color: #adb2b8 } }

    .field { margin-bottom: 14px }
    .label { display: block; font-size: 12px; line-height: 18px; font-weight: 500; margin-bottom: 4px }
    .hint { font-size: 11px; line-height: 16px; color: #81858c; margin-top: 4px }
    @media (prefers-color-scheme: dark) { .hint { color: #adb2b8 } }

    input[type="text"], input[type="number"] {
      -webkit-appearance: none; appearance: none;
      width: 100%; box-sizing: border-box; margin: 0;
      padding: 6px 8px; border-radius: 6px;
      font: inherit; font-size: 13px; line-height: 18px;
      color: inherit; background: rgb(0 0 0 / 4%);
      border: .5px solid rgb(0 0 0 / 18%); outline: none;
    }
    input:focus { border-color: #0a7cff; box-shadow: 0 0 0 3px rgb(10 124 255 / 22%) }
    input::placeholder { color: #a0a4aa }
    @media (prefers-color-scheme: dark) {
      input[type="text"], input[type="number"] { background: rgb(255 255 255 / 6%); border-color: rgb(255 255 255 / 18%) }
      input::placeholder { color: #77797e }
    }

    .chips { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 6px }
    .chip {
      display: inline-flex; align-items: center; gap: 4px;
      padding: 2px 4px 2px 8px; border-radius: 999px;
      font-size: 12px; line-height: 18px;
      background: rgb(0 0 0 / 6%);
    }
    @media (prefers-color-scheme: dark) { .chip { background: rgb(255 255 255 / 10%) } }
    .chip button {
      -webkit-appearance: none; appearance: none; border: 0; padding: 0 4px;
      width: 18px; height: 18px; border-radius: 50%;
      font: inherit; font-size: 12px; line-height: 1; color: #81858c;
      background: transparent; cursor: pointer;
    }
    .chip button:hover { background: rgb(0 0 0 / 10%); color: inherit }
    @media (prefers-color-scheme: dark) { .chip button:hover { background: rgb(255 255 255 / 14%) } }
    .empty { font-size: 12px; line-height: 18px; color: #81858c }

    .row { display: flex; gap: 8px }
    .row > input { flex: 1 }

    .status { min-height: 18px; margin: 10px 0 0; font-size: 12px; line-height: 18px }
    .status.err { color: #d70015 }
    .status.ok { color: #1a7f37 }
    @media (prefers-color-scheme: dark) {
      .status.err { color: #ff6961 } .status.ok { color: #30d158 }
    }

    .foot { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-top: 14px }
    .path { font-size: 10px; line-height: 14px; color: #a0a4aa; word-break: break-all }
    @media (prefers-color-scheme: dark) { .path { color: #77797e } }

    .btns { display: flex; gap: 8px; flex: none }
    button.act {
      -webkit-appearance: none; appearance: none;
      padding: 5px 14px; border-radius: 6px; border: .5px solid rgb(0 0 0 / 18%);
      font: inherit; font-size: 13px; line-height: 18px; font-weight: 500;
      background: #fff; color: inherit; cursor: pointer;
    }
    button.act:hover { background: rgb(0 0 0 / 4%) }
    button.act.primary { background: #0a7cff; border-color: #0a7cff; color: #fff }
    button.act.primary:hover { background: #0a6ce0 }
    button.act:disabled { opacity: .5; cursor: default }
    @media (prefers-color-scheme: dark) {
      button.act { background: rgb(255 255 255 / 10%); border-color: rgb(255 255 255 / 16%) }
      button.act:hover { background: rgb(255 255 255 / 16%) }
      button.act.primary { background: #0a7cff; border-color: #0a7cff }
      button.act.primary:hover { background: #2b8cff }
    }
  `;

  const HTML = `
    <div class="wrap" part="wrap">
      <div class="card" role="dialog" aria-modal="true" aria-labelledby="dshx-remote-title">
        <h1 id="dshx-remote-title">远程访问</h1>
        <p class="sub">手机、平板或别的电脑通过公网/局域网打开这个界面时用这些设置。</p>

        <div class="field">
          <label class="label" for="dshx-public-url">公网地址</label>
          <input id="dshx-public-url" type="text" spellcheck="false" autocomplete="off"
                 placeholder="https://d.example.com">
          <p class="hint">外面访问用的地址，dsh 用它签发登录链接；留空则只在本机可用。</p>
        </div>

        <div class="field">
          <label class="label" for="dshx-port">监听端口</label>
          <input id="dshx-port" type="number" min="1024" max="65535" step="1"
                 placeholder="默认 3080">
          <p class="hint">隧道/反向代理要跟这个端口对齐，例如 3080；留空用 3080。被占时 App 会报错，不会自己换端口。</p>
        </div>

        <div class="field">
          <label class="label">额外受信地址</label>
          <div class="chips" data-chips></div>
          <div class="row">
            <input type="text" spellcheck="false" autocomplete="off" data-host-input
                   placeholder="192.168.1.5:3080 或 nas.local">
            <button class="act" type="button" data-host-add>添加</button>
          </div>
          <p class="hint">只填 host 或 host:端口，不带 http://。公网地址的主机名会自动放行，不用重复加。</p>
        </div>

        <p class="status" data-status></p>

        <div class="foot">
          <span class="path" data-path></span>
          <span class="btns">
            <button class="act" type="button" data-cancel>取消</button>
            <button class="act primary" type="button" data-save>保存并重启</button>
          </span>
        </div>
      </div>
    </div>
  `;

  /** 建一次，之后只改内容 */
  function mount() {
    if (host) return;
    host = document.createElement('div');
    host.id = HOST_ID;
    host.style.cssText = 'position:fixed;inset:0;display:none;pointer-events:none;z-index:' + Z;
    root = host.attachShadow({ mode: 'open' });
    const style = document.createElement('style');
    style.textContent = CSS;
    root.append(style);
    const box = document.createElement('div');
    box.innerHTML = HTML;
    root.append(box.firstElementChild);

    els = {
      wrap: root.querySelector('.wrap'),
      card: root.querySelector('.card'),
      publicUrl: root.querySelector('#dshx-public-url'),
      port: root.querySelector('#dshx-port'),
      chips: root.querySelector('[data-chips]'),
      hostInput: root.querySelector('[data-host-input]'),
      hostAdd: root.querySelector('[data-host-add]'),
      status: root.querySelector('[data-status]'),
      path: root.querySelector('[data-path]'),
      cancel: root.querySelector('[data-cancel]'),
      save: root.querySelector('[data-save]'),
    };

    els.wrap.addEventListener('mousedown', (e) => {
      if (e.target === els.wrap) close(); // 点遮罩关闭，点卡片不关
    });
    els.cancel.addEventListener('click', close);
    els.save.addEventListener('click', submit);
    els.hostAdd.addEventListener('click', addHostFromInput);
    els.hostInput.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); addHostFromInput(); }
    });
    els.card.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { e.preventDefault(); close(); }
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); submit(); }
    });
    document.documentElement.append(host);
  }

  /** 当前表单里的受信地址（含本次输入框里还没点「添加」的） */
  let hosts = [];

  function renderHosts() {
    els.chips.textContent = '';
    if (!hosts.length) {
      const p = document.createElement('span');
      p.className = 'empty';
      p.textContent = '（没有额外地址）';
      els.chips.append(p);
      return;
    }
    for (const value of hosts) {
      const chip = document.createElement('span');
      chip.className = 'chip';
      const text = document.createElement('span');
      text.textContent = value;
      const del = document.createElement('button');
      del.type = 'button';
      del.textContent = '×';
      del.title = '移除';
      del.setAttribute('aria-label', '移除 ' + value);
      del.addEventListener('click', () => {
        hosts = hosts.filter((h) => h !== value);
        renderHosts();
      });
      chip.append(text, del);
      els.chips.append(chip);
    }
  }

  function addHostFromInput() {
    const raw = els.hostInput.value.trim();
    if (!raw) return;
    // 输入框里贴了整条 URL 的话，顺手取出 authority——比报错让用户自己改更省事
    const value = authorityOf(raw);
    if (!value) { setStatus('这个地址看不出主机名', 'err'); return; }
    if (!hosts.includes(value)) hosts.push(value);
    els.hostInput.value = '';
    renderHosts();
    setStatus('');
  }

  function authorityOf(text) {
    const s = text.trim();
    if (!s) return '';
    if (/^https?:\/\//i.test(s)) {
      const rest = s.replace(/^https?:\/\//i, '');
      const authority = rest.split(/[/?#]/)[0] || '';
      // 浏览器发 Host 头不带默认端口，白名单也要一致
      return authority.replace(/:(443|80)$/, '');
    }
    return s.split(/[/?#]/)[0] || '';
  }

  function setStatus(text, kind) {
    els.status.textContent = text || '';
    els.status.className = 'status' + (kind ? ' ' + kind : '');
  }

  function setBusy(busy) {
    els.save.disabled = busy;
    els.cancel.disabled = busy;
    els.publicUrl.disabled = busy;
    els.port.disabled = busy;
    els.hostAdd.disabled = busy;
    els.hostInput.disabled = busy;
    els.save.textContent = busy ? '保存中…' : '保存并重启';
  }

  function submit() {
    if (els.save.disabled) return;
    const publicUrl = els.publicUrl.value.trim().replace(/\/+$/, '');
    if (publicUrl && !/^https?:\/\/[^/\s?#]+/i.test(publicUrl)) {
      setStatus('公网地址要以 http:// 或 https:// 开头', 'err');
      els.publicUrl.focus();
      return;
    }
    const portText = els.port.value.trim();
    let port = null;
    if (portText) {
      port = Number(portText);
      if (!Number.isInteger(port) || port < 1024 || port > 65535) {
        setStatus('端口要在 1024–65535 之间', 'err');
        els.port.focus();
        return;
      }
    }
    // 输入框里还有没点「添加」的地址：别让用户白填
    if (els.hostInput.value.trim()) addHostFromInput();

    const payload = { publicUrl, port, trustedHosts: hosts };
    setStatus('');
    setBusy(true);
    try {
      window.ipc.postMessage('dshx:remote:save ' + JSON.stringify(payload));
    } catch (e) {
      setBusy(false);
      setStatus('交给 App 失败：' + e, 'err');
    }
  }

  function open(next) {
    mount();
    cfg = next || {};
    hosts = Array.isArray(cfg.trustedHosts) ? cfg.trustedHosts.slice() : [];
    els.publicUrl.value = cfg.publicUrl || '';
    els.port.value = cfg.port ? String(cfg.port) : '';
    els.hostInput.value = '';
    els.path.textContent = cfg.filePath ? '配置文件：' + cfg.filePath : '';
    renderHosts();
    setBusy(false);
    setStatus(cfg.envOverride ? '注意：当前有环境变量覆盖这些设置，表单里的值不会生效' : '', cfg.envOverride ? 'err' : '');
    lastFocus = document.activeElement;
    host.style.display = 'block';
    host.style.pointerEvents = 'auto';
    (els.publicUrl.value ? els.port : els.publicUrl).focus();
  }

  function close() {
    if (!host) return;
    host.style.display = 'none';
    host.style.pointerEvents = 'none';
    setBusy(false);
    setStatus('');
    if (lastFocus && typeof lastFocus.focus === 'function') {
      try { lastFocus.focus(); } catch (_) {}
    }
    lastFocus = null;
  }

  /** 壳的回复：{ok:true} 表示已落盘并开始重启；{ok:false,error} 是校验没过 */
  function result(res) {
    if (!host) return;
    if (res && res.ok) {
      setStatus('已保存，正在重启 dsh…页面会自动重新加载', 'ok');
      return;
    }
    setBusy(false);
    setStatus((res && res.error) || '保存失败', 'err');
  }

  window.__dshxRemoteSettings = { open, close, result };
})();
