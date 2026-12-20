(function () {
  var CSS = __DSHX_CSS__;

  // 样式先注入：它的选择器都挂在 html[data-platform='darwin'] 上，属性没打之前是空转。
  function injectStyle() {
    var root = document.documentElement;
    if (!root) return false;
    if (!document.getElementById('dshx-chrome')) {
      var style = document.createElement('style');
      style.id = 'dshx-chrome';
      style.dataset.plugin = 'dsh-x/window-controls';
      style.dataset.pluginCss = 'dsh-x/desktop-next-window-controls';
      style.textContent = CSS;
      (document.head || root).appendChild(style);
    }
    return true;
  }
  if (!injectStyle()) document.addEventListener('DOMContentLoaded', injectStyle, { once: true });

  // data-platform 必须等官方 UI 启动完再打。
  // dsh-client-shortcuts 的 detectEnvironment() 只看这个属性：一旦是 'darwin'，
  // 它就认定自己在 Electron 桌面壳里，要求 window.dshDesktop.keyboard，
  // 否则抛 "Desktop keyboard bridge unavailable"，layout/sidebar/chat 全部 pending，
  // 页面直接变成 "Failed to load plugins"。等布局挂载后再打属性，插件已经按 web
  // 模式初始化（键盘走 DOM 事件），CSS 侧照样拿到 darwin 的 48px 留白和 leading 座标。
  function mounted() {
    return document.readyState === 'complete'
      && document.body !== null
      && document.body.childElementCount > 0;
  }
  var tries = 0;
  function markPlatform() {
    var root = document.documentElement;
    if (!root) return schedule();
    tries += 1;
    // 布局一挂载就翻（约 200ms），翻太早会撞上插件初始化；最多等 15 秒兜底
    if (mounted() && tries >= 2) {
      root.dataset.platform = 'darwin';
      injectStyle();
      report();
      return;
    }
    if (tries > 150) {
      root.dataset.platform = 'darwin';
      report();
      return;
    }
    schedule();
  }
  // 把真实生效值回传给 Rust 日志，方便核对（不参与任何逻辑）
  // 200ms 时官方样式块可能还没到，所以 1s / 3s 再各报一次，看最终值。
  function report() {
    try {
      var root = document.documentElement;
      var cs = getComputedStyle(root);
      var el = document.elementFromPoint(8, 8);
      var hit = el === null ? 'none' : (el.tagName.toLowerCase()
        + (el.dataset && el.dataset.shellLeading !== undefined ? '[shell-leading]' : '')
        + '.' + String(el.className || '').split(' ').slice(0, 2).join('.'));
      var r = el === null ? null : el.getBoundingClientRect();
      var msg = 'dshx:platform ' + root.dataset.platform
        + ' clearance=' + (cs.getPropertyValue('--dsh-frame-top-clearance') || 'none')
        + ' innerH=' + window.innerHeight
        + ' at(8,8)=' + hit
        + ' top=' + (r === null ? 'none' : Math.round(r.top))
        + ' style=' + (document.getElementById('dshx-chrome') === null ? 'missing' : 'ok');
      // 顺带探一下留白带里到底有没有可点的控件（决定能不能用原生拖拽条盖住）
      var pts = [[40,24],[150,24],[300,24],[560,24],[860,24],[1060,24],[1180,24],[40,60]];
      var hits = [];
      for (var i = 0; i < pts.length; i++) {
        var e2 = document.elementFromPoint(pts[i][0], pts[i][1]);
        var nm = e2 === null ? 'null' : e2.tagName.toLowerCase() + '.' + String(e2.className || '').split(' ')[0];
        var inter = e2 === null ? false : !!(e2.closest && e2.closest('button,a,input,[role=button],summary'));
        hits.push(pts[i][0] + ',' + pts[i][1] + '=' + nm + (inter ? '!' : ''));
      }
      msg += ' band[' + hits.join(' | ') + ']';
      if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(msg);
    } catch (e) {}
  }
  setTimeout(report, 1000);
  setTimeout(report, 3000);
  function schedule() {
    setTimeout(markPlatform, 100);
  }
  if (document.readyState === 'complete') schedule();
  else window.addEventListener('load', schedule, { once: true });


  // 全屏时官方 UI 会去掉留白，需要跟着原生全屏状态翻这个标记
  window.__dshxFullscreen = function (on) {
    var root = document.documentElement;
    if (!root) return;
    if (on === true || on === 'true') root.dataset.fullscreen = 'true';
    else delete root.dataset.fullscreen;
  };

  function post(msg) {
    try {
      if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(msg);
    } catch (e) {}
  }

  // 按钮/输入框/链接上不要抢鼠标
  function interactive(el) {
    return !!(el && el.closest && el.closest(
      'button, a, input, textarea, select, label, summary,' +
      '[contenteditable="true"], [role="button"], [role="tab"], [role="menuitem"],' +
      '[role="switch"], [role="checkbox"], [data-no-drag]'
    ));
  }

  // 拖动区：优先看 CSS 的 app-region（NEXT 用 [data-window-drag]），
  // 兜底用顶部 48px 留白带——那块本来就是给红绿灯留的，点空白就该能拖窗口。
  function draggable(target, y) {
    var el = target;
    while (el && el !== document.documentElement) {
      var cs = getComputedStyle(el);
      var ar = cs.getPropertyValue('-webkit-app-region') || cs.getPropertyValue('app-region');
      if (ar) {
        ar = ar.trim();
        if (ar === 'drag') return !interactive(target);
        if (ar === 'no-drag') return false;
      }
      el = el.parentElement;
    }
    if (y <= __DSHX_TOP__) return !interactive(target);
    return false;
  }

  // 顶部留白带是“窗口标题栏”，不是文档：在这里按下不该触发文字选中，
  // 否则双击缩放会把整页文字选成蓝底白字。
  function unselect(node) {
    try {
      var sel = window.getSelection();
      if (sel && sel.rangeCount > 0) sel.removeAllRanges();
    } catch (e) {}
  }

  window.addEventListener('mousedown', function (e) {
    if (e.button !== 0 || e.defaultPrevented) return;
    if (!draggable(e.target, e.clientY)) return;
    e.preventDefault();          // 挡住 WebKit 的“按下即开始选词”
    unselect();
    // 双击的第二下不要再起拖动，否则原生拖动循环会吃掉 mouseup，dblclick 就丢了
    if (e.detail <= 1) post('dshx:drag');
  }, true);

  window.addEventListener('dblclick', function (e) {
    if (!draggable(e.target, e.clientY)) return;
    e.preventDefault();
    unselect();
    post('dshx:zoom');
  }, true);

  // 拖拽/双击之后残留的选区也清掉（比如从上方一路拖进内容区）
  window.addEventListener('mouseup', function (e) {
    if (e.clientY <= __DSHX_TOP__) unselect();
  }, true);

  // ── 页面刷新按钮 ────────────────────────────────────────────────
  // 官方 Web UI 没有刷新入口（DSH NEXT 是靠 View 菜单的 role:"reload"），
  // 这里在侧栏折叠键左边补一个同款图标按钮，点击走 IPC → 原生 reload()。
  // 类名不硬编码：CSS Modules 的名字是构建期哈希，直接从活的折叠键上克隆。
  var RELOAD_ICON = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none"'
    + ' stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"'
    + ' aria-hidden="true" focusable="false">'
    + '<path d="M20.5 12a8.5 8.5 0 1 1-2.49-6.01"/>'
    + '<path d="M20.6 3.9v5.2h-5.2"/></svg>';

  // 两个座位：侧栏展开时贴在折叠键左边；收起后侧栏只剩 HeaderLeadingControls
  // （data-sidebar-opener + 新建会话），此时把按钮挪到那一排末尾，功能不变。
  // 两个座位：展开时贴侧栏的「收起侧边栏」，收起时进宿主的 leading seat
  // （[data-shell-leading]，绝对定位在 top:11 left:88，darwin 收起态才挂载）。
  // 不能凭「第一个 data-sidebar-opener」定位：收起态里还留着一份看不见的 opener。
  function reloadSeat() {
    // 先认宿主的 leading seat：它只在收起态（和抽屉态）挂载，收起时那份「侧栏里的
    // 收起按钮」虽然还在 DOM 里，但整列宽度是 0，塞进去等于没放。
    var seat = document.querySelector('[data-shell-leading]');
    if (seat !== null) {
      var row = seat.querySelector('div[class*="_controls"]') || seat;
      return { parent: row, before: null, sample: row.querySelector('button') || seat.querySelector('button'), where: 'seat' };
    }
    var toggle = document.querySelector('button[data-sidebar-toggle]');
    if (toggle !== null && toggle.parentElement !== null) {
      return { parent: toggle.parentElement, before: toggle, sample: toggle, where: 'toggle' };
    }
    var opener = document.querySelector('button[data-sidebar-opener]');
    if (opener !== null && opener.parentElement !== null) {
      return { parent: opener.parentElement, before: null, sample: opener, where: 'opener' };
    }
    return null;
  }

  function ensureReloadButton() {
    var seat = reloadSeat();
    if (seat === null) return;
    var mine = document.getElementById('dshx-reload');
    // 已经在正确位置就原地不动，否则 observer 会被自己的搬动再触发一轮
    var placed = mine !== null && mine.isConnected && mine.parentElement === seat.parent &&
      (seat.before === null ? mine === seat.parent.lastElementChild : mine.nextElementSibling === seat.before);
    if (placed) return;
    var btn = mine;
    if (btn === null) {
      btn = document.createElement('button');
      btn.id = 'dshx-reload';
      btn.type = 'button';
      btn.dataset.dshx = 'reload';
      btn.innerHTML = RELOAD_ICON;
      btn.addEventListener('click', function (e) {
        e.preventDefault();
        e.stopPropagation();
        btn.blur();
        post('dshx:reload');
      });
    }
    if (seat.sample !== null && typeof seat.sample.className === 'string') {
      btn.className = seat.sample.className;   // 座位换了就跟着换按钮样式（都是 iconButton）
    }
    btn.setAttribute('aria-label', '刷新页面');
    btn.title = '刷新页面';
    seat.parent.insertBefore(btn, seat.before);
    // 收起态曾把按钮塞进看不见的容器里，这里回报真实位置便于排查。
    var rc = btn.getBoundingClientRect();
    post('dshx:log:reload ' + (seat.where || '?') + ' rect ' + Math.round(rc.left) + ',' + Math.round(rc.top) +
      ' ' + Math.round(rc.width) + 'x' + Math.round(rc.height) + ' in ' + window.innerWidth + 'x' + window.innerHeight);
  }

  // 侧栏会随折叠/主题重渲染，节点被 React 摘掉后补回去。
  // 防抖到下一帧，避免 observer 回调里同步再触发自己。
  var reloadPending = false;
  function scheduleReloadButton() {
    if (reloadPending) return;
    reloadPending = true;
    requestAnimationFrame(function () {
      reloadPending = false;
      try { ensureReloadButton(); } catch (e) { post('dshx:log:reload error ' + e); }
    });
  }
  function watchReloadButton() {
    scheduleReloadButton();
    if (document.body === null) return;
    new MutationObserver(scheduleReloadButton).observe(document.body, {
      childList: true,
      subtree: true
    });
  }
  // 折叠只改 grid 与样式、不一定会动子节点，光靠 MutationObserver 会漏；补一条慢轮询兜底。
  setInterval(function () { try { ensureReloadButton(); } catch (e) {} }, 1000);
  if (document.body !== null) watchReloadButton();
  else document.addEventListener('DOMContentLoaded', watchReloadButton, { once: true });

  // Cmd+R / Ctrl+R 与 NEXT 的 View→重新加载 对齐（页面自己处理过就不抢）
  window.addEventListener('keydown', function (e) {
    if (e.defaultPrevented) return;
    if (e.key !== 'r' && e.key !== 'R') return;
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
    e.preventDefault();
    post('dshx:reload');
  });
})();
