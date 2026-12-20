// L1：把 Electron 桌面版的「官网网页」能力补到 WKWebView 壳里。
//
// DSH 的 CHAT 插件（dsh-deepseek-chat）用两样桌面版才有的东西：
//   window.dshDesktop = { protocolVersion: 1, browser: { acquire, release, onOpenRequested } }
//   <webview> 自定义标签 + 它的 loadURL/executeJavaScript/dom-ready 等语义
// 这个脚本把两样都造出来，真身是壳里的一个 WKWebView 子视图（见 src/guest.rs）。
(function () {
  'use strict';
  if (window.dshDesktop && window.dshDesktop.protocolVersion === 1) return;
  if (window.__dshxGuestBridge) return;
  window.__dshxGuestBridge = true;

  var seq = 0;
  var pending = new Map();

  function send(msg) {
    try {
      window.ipc.postMessage(JSON.stringify({ dshx_guest: msg }));
    } catch (e) {
      /* 壳还没装好时静默 */
    }
  }

  function call(op, args) {
    return new Promise(function (resolve, reject) {
      var id = ++seq;
      pending.set(id, { resolve: resolve, reject: reject });
      send({ op: op, args: args, id: id });
    });
  }

  // 壳回推（异步结果 / 事件）
  window.__dshxGuestReply = function (id, ok, value, error) {
    var p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    if (ok) p.resolve(value);
    else p.reject(new Error(String(error || 'guest failed')));
  };

  // ---------- 元素登记 ----------
  var byLease = new Map();

  // 文档生命周期：DSH X 自己的语义事件（不是 Electron 的 did-*）。
  // 插件订阅 onDocumentEvent(lease, fn) 拿到 {type, url, title, ...}。
  var documentListeners = new Map();

  function emitDocument(lease, event) {
    var list = documentListeners.get(lease);
    if (!list) return;
    for (var i = 0; i < list.length; i++) {
      try {
        list[i](event);
      } catch (e) {
        /* 订阅方自己的问题 */
      }
    }
  }

  window.__dshxGuestEvent = function (payload) {
    if (!payload) return;
    var lease = String(payload.lease);
    var el = byLease.get(lease);
    if (!el) return;
    var st = el.__dshx;
    if (payload.url !== undefined && payload.url !== null) st.url = String(payload.url);
    if (payload.title !== undefined && payload.title !== null) st.title = String(payload.title);
    if (payload.loading !== undefined) st.loading = !!payload.loading;
    var type = String(payload.name);
    if (type === 'dom-ready') st.ready = true;
    if (type === 'navigation') {
      st.back = !!payload.canGoBack;
      st.fwd = !!payload.canGoForward;
    }
    emitDocument(lease, {
      type: type,
      url: payload.url === undefined || payload.url === null ? st.url : String(payload.url),
      title: st.title,
      isMainFrame: payload.isMainFrame !== false,
      canGoBack: st.back,
      canGoForward: st.fwd,
      loading: st.loading,
      errorCode: payload.errorCode,
      errorDescription: payload.errorDescription,
      message: payload.message,
    });
  };

  // 用户在官网里点了要新窗口打开的链接：桌面版会问宿主
  var openListeners = new Map();
  window.__dshxOpenRequested = function (lease, url) {
    var list = openListeners.get(String(lease));
    if (!list) return;
    for (var i = 0; i < list.length; i++) {
      try {
        list[i](String(url));
      } catch (e) {
        /* 宿主自己的问题 */
      }
    }
  };

  // ---------- <webview> 元素 ----------
  function install(el) {
    if (el.__dshx) return;
    var st = { lease: null, url: '', title: '', loading: false, back: false, fwd: false, ready: false };
    el.__dshx = st;

    el.loadURL = function (url) {
      st.url = String(url);
      if (st.lease) return call('load', [st.lease, st.url]);
      return Promise.resolve();
    };
    el.getURL = function () {
      return st.url;
    };
    el.getTitle = function () {
      return st.title;
    };
    el.isLoading = function () {
      return st.loading;
    };
    el.canGoBack = function () {
      return st.back;
    };
    el.canGoForward = function () {
      return st.fwd;
    };
    el.clearHistory = function () {
      return st.lease ? call('clear', [st.lease]) : Promise.resolve();
    };
    el.goBack = function () {
      if (st.lease) call('back', [st.lease]);
    };
    el.goForward = function () {
      if (st.lease) call('forward', [st.lease]);
    };
    el.reload = function () {
      if (st.lease) call('reload', [st.lease]);
    };
    el.stop = function () {};
    el.executeJavaScript = function (code) {
      if (!st.lease) return Promise.reject(new Error('guest not ready'));
      return call('eval', [st.lease, String(code)]);
    };

    watch(el);
  }

  // 位置/可见性/生命周期：只在真的变了才发消息，避免每帧都在过桥
  function watch(el) {
    var last = '';
    var attached = false;
    var detached = false;

    function tick() {
      window.requestAnimationFrame(tick);
      var st = el.__dshx;
      if (!el.isConnected) {
        if (attached && !detached) {
          detached = true;
          attached = false;
          call('detach', [st.lease]).catch(function () {});
        }
        return;
      }
      var name = el.getAttribute('name');
      if (!name) return;
      if (st.lease !== name) {
        st.lease = name;
        byLease.set(name, el);
      }
      var r = el.getBoundingClientRect();
      var style = window.getComputedStyle(el);
      var visible =
        r.width > 1 &&
        r.height > 1 &&
        style.display !== 'none' &&
        style.visibility !== 'hidden' &&
        Number(style.opacity || '1') > 0.05;
      var key = [
        Math.round(r.left),
        Math.round(r.top),
        Math.round(r.width),
        Math.round(r.height),
        visible ? 1 : 0,
        name,
      ].join(',');
      if (key === last) return;
      last = key;
      detached = false;
      var rect = { x: r.left, y: r.top, w: r.width, h: r.height, visible: visible };
      if (!attached) {
        attached = true;
        call('attach', [name, rect, el.getAttribute('src') || '']).catch(function () {});
      } else {
        call('rect', [name, rect]).catch(function () {});
      }
    }
    window.requestAnimationFrame(tick);
  }

  var origCreate = Document.prototype.createElement;
  Document.prototype.createElement = function (name, options) {
    var el = origCreate.call(this, name, options);
    if (String(name).toLowerCase() === 'webview') install(el);
    return el;
  };

  // ---------- dshDesktop 桥 ----------
  var browser = {
    acquire: function (workspace) {
      return call('acquire', [String(workspace)]);
    },
    release: function (lease) {
      return call('release', [String(lease)]);
    },
    /**
     * 订阅某个 guest 的文档生命周期：document-start / dom-ready / load /
     * load-start / load-stop / navigation / in-page-navigation / title /
     * load-failed / crashed。返回取消订阅函数。
     */
    onDocumentEvent: function (lease, listener) {
      var key = String(lease);
      var list = documentListeners.get(key) || [];
      list.push(listener);
      documentListeners.set(key, list);
      return function () {
        var now = documentListeners.get(key) || [];
        var idx = now.indexOf(listener);
        if (idx >= 0) now.splice(idx, 1);
        if (now.length === 0) documentListeners.delete(key);
      };
    },
    onOpenRequested: function (lease, listener) {
      var key = String(lease);
      var list = openListeners.get(key) || [];
      list.push(listener);
      openListeners.set(key, list);
      return function () {
        var now = openListeners.get(key) || [];
        var idx = now.indexOf(listener);
        if (idx >= 0) now.splice(idx, 1);
        if (now.length === 0) openListeners.delete(key);
      };
    },
  };

  Object.defineProperty(window, 'dshDesktop', {
    value: { protocolVersion: 1, browser: browser },
    enumerable: false,
    configurable: false,
    writable: false,
  });
})();
