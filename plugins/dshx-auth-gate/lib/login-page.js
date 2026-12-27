/**
 * The sign-in page, rendered in two languages. Kept dependency-free so the
 * gate works before any client bundle loads.
 * @module dshx-auth-gate/login-page
 */

/**
 * Escape text for HTML text and attribute positions.
 * @param value - raw text.
 * @returns escaped text.
 */
function escapeHtml(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

const COPY = {
  zh: {
    title: '登录',
    subtitle: '此 DSH 实例只对授权设备开放',
    user: '账号',
    password: '密码',
    submit: '登录',
    remember: '登录一次，30 天内无需重输',
    switchLang: 'English',
    badCredentials: '账号或密码不正确',
    badRequest: '请求无效，请重试',
    locked: '尝试次数过多，请稍后再试',
    noUsers: '尚未创建账号。请在服务器上运行：',
    footer: '认证由 dshx-auth-gate 提供',
  },
  en: {
    title: 'Sign in',
    subtitle: 'This DSH instance is limited to authorized devices',
    user: 'Account',
    password: 'Password',
    submit: 'Sign in',
    remember: 'Stay signed in for 30 days',
    switchLang: '中文',
    badCredentials: 'Wrong account or password',
    badRequest: 'Invalid request, please retry',
    locked: 'Too many attempts, try again later',
    noUsers: 'No account exists yet. On the host, run:',
    footer: 'Authenticated by dshx-auth-gate',
  },
};

/**
 * Pick the copy for one language tag.
 * @param lang - 'zh' or 'en'.
 * @returns the copy table.
 */
function copyFor(lang) {
  return COPY[lang] ?? COPY.zh;
}

/**
 * Render the whole page.
 * @param options - page inputs.
 * @param options.lang - 'zh' or 'en'.
 * @param options.csrf - CSRF token for the hidden field.
 * @param options.next - post-login path, or ''.
 * @param options.error - 'credentials' | 'request' | 'locked' | ''.
 * @param options.hasUsers - false when the gate has no accounts yet.
 * @param options.title - instance title shown in the header.
 * @returns HTML document.
 */
export function renderLoginPage(options) {
  const lang = options.lang === 'en' ? 'en' : 'zh';
  const copy = copyFor(lang);
  const errorText =
    options.error === 'credentials'
      ? copy.badCredentials
      : options.error === 'locked'
        ? copy.locked
        : options.error === 'request'
          ? copy.badRequest
          : '';
  const other = lang === 'zh' ? 'en' : 'zh';
  const switchHref = `/__gate/login?lang=${other}${options.next ? `&next=${encodeURIComponent(options.next)}` : ''}`;
  const disabled = options.hasUsers ? '' : ' disabled';
  const setupHint = options.hasUsers
    ? ''
    : `<p class="setup">${copy.noUsers}<code>dshx-gate useradd &lt;name&gt; --data-dir ${escapeHtml(options.dataDir ?? '~/.dsh/auth-gate')}</code></p>`;

  return `<!doctype html>
<html lang="${lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="referrer" content="no-referrer">
<meta name="robots" content="noindex, nofollow">
<title>${copy.title} · ${escapeHtml(options.title)}</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body {
    margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 24px;
    background: radial-gradient(1200px 600px at 50% -10%, #1c2333 0%, #0d1017 60%, #090b10 100%);
    color: #e7ecf3;
    font: 15px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
    -webkit-font-smoothing: antialiased;
  }
  .card {
    width: 100%; max-width: 380px; padding: 28px 26px 22px;
    background: rgba(23, 28, 38, .82); border: 1px solid rgba(255, 255, 255, .08);
    border-radius: 18px; box-shadow: 0 24px 60px rgba(0, 0, 0, .55);
    backdrop-filter: blur(14px);
  }
  .brand { display: flex; align-items: center; gap: 10px; margin-bottom: 18px; }
  .dot { width: 9px; height: 9px; border-radius: 50%; background: #4d7cff; box-shadow: 0 0 0 4px rgba(77, 124, 255, .18); }
  .brand strong { font-size: 14px; letter-spacing: .01em; }
  h1 { margin: 0 0 4px; font-size: 20px; font-weight: 600; letter-spacing: -.01em; }
  .sub { margin: 0 0 20px; color: #93a0b4; font-size: 13px; }
  label { display: block; margin-bottom: 14px; }
  label span { display: block; margin-bottom: 6px; font-size: 12.5px; color: #9aa7bb; }
  input {
    width: 100%; padding: 11px 13px; font-size: 15px; color: #eef2f8;
    background: rgba(9, 12, 18, .75); border: 1px solid rgba(255, 255, 255, .12);
    border-radius: 10px; outline: none; transition: border-color .15s, box-shadow .15s;
  }
  input:focus { border-color: #4d7cff; box-shadow: 0 0 0 3px rgba(77, 124, 255, .18); }
  button {
    width: 100%; margin-top: 6px; padding: 11px 14px; font-size: 15px; font-weight: 600;
    color: #fff; background: linear-gradient(180deg, #4d7cff, #3a63e0);
    border: 0; border-radius: 10px; cursor: pointer; transition: filter .15s;
  }
  button:hover:not(:disabled) { filter: brightness(1.08); }
  button:disabled { opacity: .5; cursor: not-allowed; }
  .error { margin: 0 0 14px; padding: 9px 12px; font-size: 13px; color: #ffd7d7;
    background: rgba(220, 68, 68, .16); border: 1px solid rgba(220, 68, 68, .32); border-radius: 9px; }
  .remember { margin: 14px 0 0; font-size: 12px; color: #7f8ca1; text-align: center; }
  .setup { margin: 16px 0 0; padding: 11px 12px; font-size: 12px; color: #ffd9a0;
    background: rgba(214, 148, 40, .12); border: 1px solid rgba(214, 148, 40, .28); border-radius: 9px; }
  .setup code { display: block; margin-top: 7px; font-size: 11.5px; color: #ffe9c4; word-break: break-all; }
  footer { margin-top: 18px; display: flex; justify-content: space-between; align-items: center;
    font-size: 11.5px; color: #64708a; }
  footer a { color: #8ba0c8; text-decoration: none; }
  footer a:hover { text-decoration: underline; }
</style>
</head>
<body>
  <main class="card">
    <div class="brand"><span class="dot"></span><strong>${escapeHtml(options.title)}</strong></div>
    <h1>${copy.title}</h1>
    <p class="sub">${copy.subtitle}</p>
    ${errorText ? `<p class="error" role="alert">${escapeHtml(errorText)}</p>` : ''}
    <form method="post" action="/__gate/login" autocomplete="on">
      <input type="hidden" name="csrf" value="${escapeHtml(options.csrf)}">
      <input type="hidden" name="next" value="${escapeHtml(options.next ?? '')}">
      <label><span>${copy.user}</span>
        <input name="username" type="text" autocomplete="username" autocapitalize="none"
               autocorrect="off" spellcheck="false" required autofocus${disabled}></label>
      <label><span>${copy.password}</span>
        <input name="password" type="password" autocomplete="current-password" required${disabled}></label>
      <button type="submit"${disabled}>${copy.submit}</button>
    </form>
    <p class="remember">${copy.remember}</p>
    ${setupHint}
    <footer><span>${copy.footer}</span><a href="${switchHref}">${copy.switchLang}</a></footer>
  </main>
</body>
</html>
`;
}
