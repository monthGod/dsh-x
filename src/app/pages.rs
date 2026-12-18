//! 三态 UI：加载中 / 错误 / 休眠。
//!
//! 全部用 `load_html` 内嵌，不建自定义协议、不依赖文件系统：
//! 同一个 webview 里换文档即可，页面进程不变（决策 2）。
//!
//! 错误页的「重试」按钮通过 `window.ipc.postMessage("dshx:retry")` 交给宿主，
//! 对应 `with_ipc_handler`。

use crate::support::errors::{Code, Failure};

pub const LOADING: &str = r#"<!doctype html>
<html lang="zh"><head><meta charset="utf-8">
<meta name="color-scheme" content="light dark">
<style>
  /* 与 dsh web 的启动页（Desktop 注入的 loadingStyle + 前端 _boot_ 卡片）逐像素对齐：
     白底 / 黑底、HARNESS wordmark、20px 环形 spinner、次要色提示语。
     这样从壳的加载页切到网页自己的启动页时看不出接缝。 */
  :root{
    --dsh-boot-label-primary:#0f1115;
    --dsh-boot-label-tertiary:#81858c;
    --dsh-boot-border:rgb(0 0 0 / 10%);
    --dsh-boot-brand:#0f1115;
    --dsh-boot-arc:72deg;
  }
  @media (prefers-color-scheme:dark){
    :root{
      --dsh-boot-label-primary:#f9fafb;
      --dsh-boot-label-tertiary:#adb2b8;
      --dsh-boot-border:rgb(255 255 255 / 12%);
      --dsh-boot-brand:#f9fafb;
    }
  }
  html,body{height:100%;margin:0}
  html{-webkit-text-size-adjust:100%;text-size-adjust:100%}
  body{
    display:grid;place-items:center;background:#fff;
    color:var(--dsh-boot-label-primary);
    font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Hiragino Sans GB","Microsoft YaHei","Helvetica Neue",Helvetica,Arial,sans-serif;
    -webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale;
    user-select:none;-webkit-user-select:none
  }
  @media (prefers-color-scheme:dark){ body{background:#000} }
  .card{display:flex;flex-direction:column;align-items:center;gap:16px}
  .wordmark{font-size:16px;line-height:24px;font-weight:600;letter-spacing:.08em;
    color:var(--dsh-boot-label-primary)}
  .hint{font-size:12px;line-height:18px;color:var(--dsh-boot-label-tertiary)}
  .spinner{position:relative;width:20px;height:20px;border-radius:50%;
    border:2px solid var(--dsh-boot-border);animation:_spin .8s linear infinite}
  .spinner:after{content:"";position:absolute;inset:-2px;border-radius:50%;
    background:conic-gradient(var(--dsh-boot-brand) var(--dsh-boot-arc,72deg),transparent 0);
    -webkit-mask:radial-gradient(farthest-side,transparent calc(100% - 2px),#000 0);
    mask:radial-gradient(farthest-side,transparent calc(100% - 2px),#000 0)}
  @keyframes _spin{to{transform:rotate(360deg)}}
</style></head>
<body><div class="card" data-dsh-boot>
  <div class="wordmark">HARNESS</div>
  <div class="spinner"></div>
  <div class="hint">Loading plugins…</div>
</div></body></html>"#;

pub const SLEEP: &str = r#"<!doctype html>
<html lang="zh"><head><meta charset="utf-8">
<meta name="color-scheme" content="light dark">
<style>
  html,body{height:100%;margin:0;background:#fbfbfd;color:#8e8e93;
    font:13px/1.7 -apple-system,BlinkMacSystemFont,sans-serif;
    display:grid;place-items:center;user-select:none;-webkit-user-select:none}
  .box{text-align:center}
  .title{color:#3a3a3c;font-size:15px;margin-bottom:6px}
  @media (prefers-color-scheme:dark){
    html,body{background:#1c1c1e} .title{color:#e5e5e7}
  }
</style></head>
<body><div class="box">
  <div class="title">已休眠</div>
  <div>页面已释放以节省内存<br>点按窗口恢复会话</div>
</div></body></html>"#;

/// 红灯错误页：错误码 + 文案 + 详情 + 重试
pub fn error_page(f: &Failure) -> String {
    let title = escape(f.code.message());
    let code = escape(f.code.as_str());
    let detail = escape(&f.detail);
    let detail_block = if detail.is_empty() {
        String::new()
    } else {
        format!(r#"<pre class="detail">{detail}</pre>"#)
    };
    // 重试按钮：postMessage 给宿主
    let hint = match f.code {
        Code::NotFound => "安装后点重试，或设置 DSH_BIN 指定路径",
        Code::PortBusyNonHttp => "设置 DSH_X_PORT 换一个端口",
        _ => "点重试会重新走一遍启动流程",
    };
    format!(
        r#"<!doctype html>
<html lang="zh"><head><meta charset="utf-8">
<meta name="color-scheme" content="light dark">
<style>
  html,body{{height:100%;margin:0;background:#fbfbfd;color:#3a3a3c;
    font:14px/1.65 -apple-system,BlinkMacSystemFont,"SF Pro Text",sans-serif;
    display:grid;place-items:center}}
  .box{{max-width:520px;padding:0 32px;transform:translateY(-4vh)}}
  .badge{{display:inline-block;font:11px/1 ui-monospace,SFMono-Regular,monospace;
    letter-spacing:.06em;text-transform:uppercase;color:#c0392b;
    border:1px solid #e6b0aa;border-radius:4px;padding:4px 7px;margin-bottom:16px}}
  h1{{font-size:17px;font-weight:600;margin:0 0 10px;line-height:1.5}}
  p.hint{{color:#8e8e93;margin:0 0 20px;font-size:13px}}
  pre.detail{{white-space:pre-wrap;word-break:break-word;font:12px/1.6
    ui-monospace,SFMono-Regular,monospace;color:#8e8e93;background:#f2f2f7;
    border-radius:6px;padding:10px 12px;margin:0 0 20px;max-height:150px;overflow:auto}}
  button{{font:inherit;font-size:13px;padding:7px 18px;border-radius:6px;
    border:1px solid #d1d1d6;background:#fff;color:#3a3a3c;cursor:pointer}}
  button:hover{{background:#f2f2f7}}
  button:active{{transform:scale(.98)}}
  @media (prefers-color-scheme:dark){{
    html,body{{background:#1c1c1e;color:#e5e5e7}}
    .badge{{color:#ff6b5e;border-color:#5c2b26}}
    pre.detail{{background:#2c2c2e;color:#9b9ba1}}
    button{{background:#2c2c2e;border-color:#3a3a3c;color:#e5e5e7}}
    button:hover{{background:#3a3a3c}}
  }}
</style></head>
<body><div class="box">
  <div class="badge">{code}</div>
  <h1>{title}</h1>
  <p class="hint">{hint}</p>
  {detail_block}
  <button onclick="window.ipc.postMessage('dshx:retry')">重试</button>
</div></body></html>"#
    )
}

/// 极简 HTML 转义（只需要处理会破坏属性/文本的四个字符）
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
