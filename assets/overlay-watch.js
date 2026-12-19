// 页面浮层监视器：把「DSH 页面自己画在最上层的东西」的位置报给原生宿主。
//
// 为什么需要它：Electron 里官网网页是 DOM 里的 <webview>，设置对话框/菜单的
// z-index 天然压在它上面；我们这边官网网页是独立的原生 WKWebView 子视图，
// 永远盖在页面之上，页面里画的对话框反而会被它切掉一半。
//
// 所以由页面自己说「我这儿有浮层」，宿主据此让 guest 让位（挪出窗外，
// 见 platform/guest.rs 的 place()）。检测用通用 ARIA 语义，不认 DSH 的类名：
//   - role=dialog / alertdialog / aria-modal=true / <dialog open>：模态对话框
//   - role=menu / listbox：弹出菜单
// 只上报并集矩形，是否真和 guest 重叠、要不要让位由原生判断（页面不知道
// guest 的矩形，也不该知道）。
(() => {
  const SELECTOR = [
    '[role="dialog"]',
    '[role="alertdialog"]',
    '[aria-modal="true"]',
    'dialog[open]',
    '[role="menu"]',
    '[role="listbox"]',
  ].join(',');

  let last = '\u0000';        // 上次上报的矩形签名，避免重复 IPC
  let frame = 0;
  let started = false;

  const post = (rect, n, dbg) => {
    const ipc = window.ipc;
    if (!ipc || typeof ipc.postMessage !== 'function') return false;
    const body = { dshxOverlay: rect, dshxOverlayN: n };
    if (dbg && dbg.length) body.dshxOverlayDbg = dbg;
    ipc.postMessage(JSON.stringify(body));
    return true;
  };

  // 真的画在屏幕上了吗？只看元素自身的 computed style 不够：DSH 把对话框
  // 关掉后仍然挂在 DOM 里，靠祖先元素的 opacity:0 / visibility:hidden 收起来，
  // 而 opacity 不会以计算值继承给子元素——所以必须一路往上查。
  const reason = (el, r) => {
    if (r.width < 1 || r.height < 1) return 'rect';
    if (typeof el.checkVisibility === 'function') {
      try {
        if (!el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return 'checkVis';
      } catch (_) {
        /* 老 WebKit 只认无参调用，落到下面的手工检查 */
      }
    }
    // 注意：不查 aria-hidden / inert。模态打开时 DSH（Radix 风格）会给整个应用根
    // 节点加 aria-hidden/inert，而弹框自己也可能渲染在该根节点内——按 ARIA 判会
    // 把真正的弹框一起否掉。只认 CSS 层的可见性。
    for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
      const cs = getComputedStyle(node);
      if (cs.display === 'none') return 'ancDisplay:' + (node.tagName || '?');
      if (cs.visibility === 'hidden') return 'ancVis:' + (node.tagName || '?');
      const op = parseFloat(cs.opacity);
      if (!Number.isNaN(op) && op < 0.05) return 'ancOpacity:' + (node.tagName || '?');
    }
    return '';
  };
  const rendered = (el, r) => reason(el, r) === '';

  const scan = () => {
    let x1 = Infinity, y1 = Infinity, x2 = -Infinity, y2 = -Infinity;
    let n = 0;
    let els;
    try {
      els = document.querySelectorAll(SELECTOR);
    } catch (_) {
      return;
    }
    const dbg = [];
    for (const el of els) {
      const r = el.getBoundingClientRect();
      const why = reason(el, r);
      if (dbg.length < 10) {
        dbg.push(`${el.tagName}|${el.getAttribute('role') || ''}|${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)}x${Math.round(r.height)}|${why || 'ok'}`);
      }
      if (why) continue;
      n++;
      if (r.left < x1) x1 = r.left;
      if (r.top < y1) y1 = r.top;
      if (r.right > x2) x2 = r.right;
      if (r.bottom > y2) y2 = r.bottom;
    }
    const rect = x2 > x1 && y2 > y1
      ? {
          x: Math.round(x1),
          y: Math.round(y1),
          w: Math.round(x2 - x1),
          h: Math.round(y2 - y1),
        }
      : null;
    const key = rect ? `${rect.x},${rect.y},${rect.w},${rect.h}` : '';
    if (key === last) return;
    if (!post(rect, n, dbg)) return;   // IPC 还没就绪：不记签名，下一帧重试
    last = key;
  };

  const schedule = () => {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      scan();
    });
  };

  const start = () => {
    if (started) return;
    started = true;
    const target = document.documentElement || document;
    if (!target) return;
    try {
      new MutationObserver(schedule).observe(target, {
        subtree: true,
        childList: true,
        attributes: true,
        attributeFilter: ['style', 'class', 'role', 'aria-modal', 'open', 'hidden'],
      });
    } catch (_) {
      /* 观察不到就退化成下面的定时重扫 */
    }
    addEventListener('resize', schedule, { passive: true });
    document.addEventListener('scroll', schedule, { passive: true, capture: true });
    scan();
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start, { once: true });
  }
  start();
  // 保底：有些浮层靠 CSS 动画/JS 定位，不触发属性变更，低频兜一遍
  setInterval(schedule, 500);
})();
