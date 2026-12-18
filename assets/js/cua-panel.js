(function () {
  var ID = 'dshx-cua-help';
  var SCREEN = ['屏幕录制', 'Screen Recording'];
  var ACCESS = ['辅助功能', 'Accessibility'];
  var cachedPath = '';

  function text(el) { return (el.textContent || '').trim(); }
  function post(msg) {
    try { if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(msg); } catch (e) {}
  }
  function hasAny(s, arr) {
    for (var i = 0; i < arr.length; i++) if (s.indexOf(arr[i]) >= 0) return true;
    return false;
  }

  // Rust 回填路径
  window.__dshxCuaPath = function (p) {
    cachedPath = String(p || '');
    var el = document.getElementById(ID + '-path');
    if (el) el.textContent = cachedPath || '未找到 helper：请确认 dsh 已安装（或已在 profile 里设置 helperPath）';
  };

  // 找最小的、同时含「屏幕录制」和「辅助功能」的容器 —— 就是那张权限卡片
  function pageCard() {
    var label = null;
    for (var i = 0; i < SCREEN.length && label === null; i++) {
      var els = document.body.querySelectorAll('*');
      for (var j = 0; j < els.length; j++) {
        var e = els[j];
        if (e.childElementCount === 0 && text(e) === SCREEN[i]) { label = e; break; }
      }
    }
    if (label === null) return null;
    var node = label.parentElement;
    var fallback = node;
    while (node && node !== document.body) {
      var t = text(node);
      if (hasAny(t, ACCESS) && (t.indexOf('允许') >= 0 || t.indexOf('Allow') >= 0)) return node;
      node = node.parentElement;
    }
    var up = label.parentElement;
    while (up && up !== document.body) {
      if (hasAny(text(up), ACCESS)) return up;
      up = up.parentElement;
    }
    return fallback;
  }

  function mkButton(label, onClick) {
    var b = document.createElement('button');
    b.type = 'button';
    b.textContent = label;
    b.style.cssText = 'appearance:none;font:inherit;font-size:12px;line-height:1.5;'
      + 'padding:4px 10px;border-radius:8px;cursor:pointer;'
      + 'border:1px solid rgba(127,127,127,0.35);background:rgba(127,127,127,0.08);color:inherit;';
    b.addEventListener('click', function (e) { e.preventDefault(); onClick(b); });
    return b;
  }

  function build() {
    var card = pageCard();
    if (card === null) return;
    var existing = document.getElementById(ID);
    if (existing !== null) {
      if (card.contains(existing)) return; // 已经在正确位置
      existing.remove();
    }

    var box = document.createElement('div');
    box.id = ID;
    box.style.cssText = 'margin-top:10px;padding:10px 12px;border-radius:8px;'
      + 'border:1px solid rgba(127,127,127,0.25);background:rgba(127,127,127,0.06);'
      + 'font-size:12px;line-height:1.6;color:inherit;';

    var title = document.createElement('div');
    title.textContent = 'DSH X 正在使用的这一份';
    title.style.cssText = 'font-weight:600;margin-bottom:4px;';
    box.appendChild(title);

    var path = document.createElement('div');
    path.id = ID + '-path';
    path.textContent = cachedPath || '正在读取路径…';
    path.style.cssText = 'font-family:ui-monospace,SFMono-Regular,Menlo,monospace;'
      + 'font-size:11px;word-break:break-all;user-select:text;-webkit-user-select:text;'
      + 'opacity:0.85;margin-bottom:8px;';
    box.appendChild(path);

    var row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:6px;flex-wrap:wrap;';
    row.appendChild(mkButton('在 Finder 中显示', function () { post('dshx:cua:reveal'); }));
    row.appendChild(mkButton('打开屏幕录制设置', function () { post('dshx:cua:pane:screen'); }));
    row.appendChild(mkButton('打开辅助功能设置', function () { post('dshx:cua:pane:accessibility'); }));
    box.appendChild(row);

    // 重置：要点两次，且只有 4 秒窗口 —— 不替用户做这个决定
    var reset = mkButton('重置授权', function (b) {
      if (b.dataset.armed !== '1') {
        b.dataset.armed = '1';
        b.textContent = '再点一次确认重置';
        b.style.borderColor = 'rgba(220,80,80,0.7)';
        b.style.color = 'rgb(220,80,80)';
        setTimeout(function () {
          b.dataset.armed = '0';
          b.textContent = '重置授权';
          b.style.borderColor = 'rgba(127,127,127,0.35)';
          b.style.color = 'inherit';
        }, 4000);
        return;
      }
      b.dataset.armed = '0';
      b.textContent = '重置授权';
      b.style.borderColor = 'rgba(127,127,127,0.35)';
      b.style.color = 'inherit';
      post('dshx:cua:reset');
    });
    var tail = document.createElement('div');
    tail.style.cssText = 'display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-top:8px;';
    tail.appendChild(reset);
    var hint = document.createElement('span');
    hint.textContent = '重置会同时清掉同 bundle id 的其它安装（如 DSH NEXT）';
    hint.style.cssText = 'opacity:0.6;font-size:11px;';
    tail.appendChild(hint);
    box.appendChild(tail);

    card.appendChild(box);
    if (cachedPath === '') post('dshx:cua:path');
  }

  var pending = false;
  function schedule() {
    if (pending) return;
    pending = true;
    setTimeout(function () { pending = false; try { build(); } catch (e) {} }, 300);
  }

  var mo = new MutationObserver(schedule);
  mo.observe(document.documentElement, { childList: true, subtree: true });
  window.addEventListener('load', schedule);
  schedule();
})();
