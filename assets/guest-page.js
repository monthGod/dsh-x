// 注入到「官网 guest」（chat.deepseek.com 那个 WKWebView）里的探针：
// 只把状态回传，不碰页面内容。主页面侧的桥见 guest-bridge.js。
//
// 这里用 DSH X 自己的文档生命周期语义（document-start / dom-ready / load / …），
// 不再复刻 Electron 的 did-* 事件名：插件只关心「发生了什么」，不关心宿主是谁。
(function () {
  'use strict';
  if (window.__dshxGuestProbe) return;
  window.__dshxGuestProbe = true;

  function post(name, extra) {
    try {
      var payload = { name: name, url: location.href, title: document.title };
      if (extra) for (var k in extra) payload[k] = extra[k];
      window.webkit.messageHandlers.dshxGuest.postMessage(JSON.stringify(payload));
    } catch (e) {
      /* 页面可能正在卸载 */
    }
  }

  post('load-start');
  // 本轮注入发生在文档起点：这是「新主文档开始」的唯一可信信号，
  // 插件的 resetDocumentPresentation 依赖它重新走一遍适配。
  post('document-start', { isMainFrame: true });

  document.addEventListener('DOMContentLoaded', function () {
    post('dom-ready');
  });

  window.addEventListener('load', function () {
    post('load');
    post('load-stop');
  });

  window.addEventListener('hashchange', function () {
    post('in-page-navigation');
  });
  window.addEventListener('popstate', function () {
    post('in-page-navigation');
  });

  var lastUrl = location.href;
  var lastTitle = document.title;
  setInterval(function () {
    if (location.href !== lastUrl) {
      lastUrl = location.href;
      post('navigation');
    }
    if (document.title !== lastTitle) {
      lastTitle = document.title;
      post('title');
    }
  }, 500);

  window.addEventListener('error', function (event) {
    if (event && event.target && event.target.tagName === 'IFRAME') return;
  });
})();

// 诊断用（DSH_X_AUTO_PROBE=1 时才注入）：把账号行候选的结构签名回传，
// 只报标签/类名/尺寸，不读任何对话内容。
(function () {
  if (!window.__dshxProbe) return;
  if (!/(^|\.)deepseek\.com$/.test(location.hostname)) return;
  function sig(el, depth) {
    if (!el) return null;
    var r = el.getBoundingClientRect();
    var o = {
      t: el.tagName,
      c: String(el.className || '').slice(0, 48),
      n: el.childElementCount,
      w: Math.round(r.width),
      h: Math.round(r.height),
      svg: el.querySelectorAll('svg').length,
      img: el.querySelectorAll('img').length
    };
    if (depth > 0 && el.childElementCount > 0) {
      o.k = [];
      for (var i = 0; i < Math.min(el.childElementCount, 4); i++) o.k.push(sig(el.children[i], depth - 1));
    }
    return o;
  }
  setTimeout(function () {
    try {
      var rows = Array.prototype.slice.call(document.querySelectorAll('div[tabindex="0"]')).slice(0, 6);
      var bodyText = String((document.body && document.body.innerText) || '');
      var out = {
        url: location.href,
        iw: window.innerWidth,
        dpr: window.devicePixelRatio,
        // 只做计数，不回传任何文本内容
        counts: {
          rows: document.querySelectorAll('div[tabindex="0"]').length,
          imgs: document.querySelectorAll('img').length,
          loginWords: (bodyText.match(/登录|Log in|Sign in/g) || []).length,
          textLen: bodyText.length
        },
        cookieLen: String(document.cookie || '').length,
        rows: rows.map(function (el) {
          var r = el.getBoundingClientRect();
          return {
            w: Math.round(r.width), h: Math.round(r.height), n: el.childElementCount,
            svg: el.querySelectorAll('svg').length, img: el.querySelectorAll('img').length,
            textLen: (el.textContent || '').trim().length,
            first: sig(el.firstElementChild, 1),
            parent: String((el.parentElement && el.parentElement.className) || '').slice(0, 48)
          };
        })
      };
      window.webkit.messageHandlers.dshxGuest.postMessage(JSON.stringify({ name: 'probe', url: location.href, title: JSON.stringify(out) }));
    } catch (e) {
      window.webkit.messageHandlers.dshxGuest.postMessage(JSON.stringify({ name: 'probe', url: location.href, title: 'ERR ' + String(e) }));
    }
  }, 6000);
})();
