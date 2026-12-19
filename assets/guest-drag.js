// 官网网页（guest）里的窗口拖动。
//
// 为什么需要这一份：guest 是原生 WKWebView 子视图，盖在宿主页面之上。宿主页面
// 那份 chrome-init.js 里的拖动逻辑只在页面自己的 webview 上跑，鼠标落到 guest 上
// 就完全收不到了。CHAT 模式的主体面板整块都是 guest，于是顶部那条"标题栏"按下去
// 拖不动窗口——Electron 版靠 `-webkit-app-region: drag`，而 WKWebView 不认这个属性。
//
// 做法：在 guest 里复刻同一套判定（顶部留白带 + 排除交互元素），按下时通过
// messageHandlers 同步回调原生。WKScriptMessageHandler 是在 mousedown 派发过程中
// 同栈调用的，所以原生侧此刻取 NSApp.currentEvent 拿到的正是这次按下事件，
// performWindowDragWithEvent: 才能真的把窗口拖起来。
(function () {
  if (window.__dshxGuestDrag) return;
  window.__dshxGuestDrag = true;

  // 顶部留白带高度：和 Electron 版 dsh-chat-window-drag-row 的 rowHeight(40) 对齐
  var STRIP = 40;

  function post(name) {
    try {
      window.webkit.messageHandlers[name].postMessage('1');
      return true;
    } catch (e) {
      return false;
    }
  }

  // 按钮/输入框/链接上不要抢鼠标，否则官网自己的标题栏按钮就点不动了
  function interactive(el) {
    return !!(el && el.closest && el.closest(
      'button, a, input, textarea, select, label, summary,' +
      '[contenteditable="true"], [role="button"], [role="tab"], [role="menuitem"],' +
      '[role="switch"], [role="checkbox"], [data-no-drag]'
    ));
  }

  function draggable(e) {
    return e.clientY <= STRIP && !interactive(e.target);
  }

  function unselect() {
    try {
      var sel = window.getSelection();
      if (sel && sel.rangeCount > 0) sel.removeAllRanges();
    } catch (e) {}
  }

  window.addEventListener('mousedown', function (e) {
    if (e.button !== 0 || e.defaultPrevented) return;
    if (!draggable(e)) return;
    // 挡住 WebKit 的“按下即开始选词”，否则页面会先选中一片文字再拖窗口
    e.preventDefault();
    unselect();
    // 双击的第二下不要再起拖动：原生拖动循环会吃掉 mouseup，dblclick 就丢了
    if (e.detail <= 1) post('dshxDrag');
  }, true);

  window.addEventListener('dblclick', function (e) {
    if (!draggable(e)) return;
    e.preventDefault();
    unselect();
    post('dshxZoom');
  }, true);

  window.addEventListener('mouseup', function (e) {
    if (e.clientY <= STRIP) unselect();
  }, true);
})();
