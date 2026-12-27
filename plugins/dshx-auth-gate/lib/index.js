/**
 * Password gate for a DSH web listener.
 *
 * Two layers of credentials, one prompt:
 *  - this plugin's own account + 30-day sliding session cookie decides who may
 *    load the app at all;
 *  - the official `authentication-token` cookie is re-minted silently by
 *    bouncing a first-time or expired browser through the launch URL, so the
 *    user never sees the official token exchange.
 *
 * The official cookie format and launch token are private host state, so the
 * gate never forges them: it only redirects to a launch URL that the host
 * itself advertised through `webserver/entry-url`.
 * @module dshx-auth-gate
 */
import { GateStore, resolveDataDir } from './store.js';
import { attachMobileInjection } from './remote.js';
import {
  deviceId,
  hashPassword,
  randomToken,
  safeEqualText,
  seal,
  unseal,
  verifyPassword,
} from './crypto.js';
import { parseCookies, serializeCookie } from './cookies.js';
import { renderLoginPage } from './login-page.js';
import { readSettingsFile, settingsFrom, writeSettingsFile } from './settings.js';
import { ADMIN_PATH, registerAdmin } from './admin.js';

export const name = 'dshx-auth-gate';
export const inject = ['webServer'];

const DAY_MS = 86_400_000;
const BODY_LIMIT = 8 * 1024;

/**
 * The gate installed by this process, reachable from the settings page and the
 * smoke tests. `apply` assigns it; nothing else writes to it.
 * @type {object|undefined}
 */
let activeGate;

/**
 * The live gate, or undefined when this process never installed one.
 * @returns the gate instance.
 */
export function active() {
  return activeGate;
}

/**
 * The address this instance publishes, as the host knows it.
 *
 * Two sources, in the order the host itself uses: the Web runtime's advertised
 * root (what `--public-url` sets, otherwise the listener origin), then the
 * listener origin directly. Both can be unavailable — the origin lookup throws
 * before the listener binds, and a headless host may provide neither — so every
 * step is guarded and an unknown address is simply ''.
 * @param gate - gate instance.
 * @returns address without a trailing slash, or ''.
 */
function advertisedUrl(gate) {
  const clean = (value) => {
    if (typeof value !== 'string') return '';
    const trimmed = value.trim();
    return /^https?:\/\//i.test(trimmed) ? trimmed.replace(/\/+$/, '') : '';
  };
  try {
    const app = typeof gate.ctx.get === 'function' ? gate.ctx.get('webApp') : undefined;
    const fromApp = clean(app?.getAdvertisedUrl?.());
    if (fromApp) return fromApp;
  } catch {
    // No web runtime mounted, or it is not ready yet.
  }
  try {
    return clean(gate.ctx.webServer?.getOrigin?.());
  } catch {
    // The listener has not bound a port yet.
  }
  return '';
}

/**
 * The address used for the public https questions: the operator's own answer
 * when they gave one, otherwise whatever the host advertises.
 * @param gate - gate instance.
 * @returns address without a trailing slash, or ''.
 */
function effectivePublicUrl(gate) {
  return gate.settings.publicUrl || advertisedUrl(gate);
}

/**
 * Whether this very request reached us over TLS.
 *
 * `auto` used to consult only the published address, which broke the login page
 * on every plain-HTTP entry: a `Secure` cookie is dropped by the browser when
 * the page itself was loaded over http, so the CSRF cookie never came back and
 * every submit looked forged. The question "should this cookie carry Secure"
 * is a property of the connection that is carrying it, not of the address the
 * operator advertises.
 * @param gate - gate instance.
 * @param req - HTTP request, or undefined when no request is in hand.
 * @returns true when the browser reached us over TLS.
 */
function secureCookies(gate, req) {
  if (gate.settings.cookieSecure === 'always') return true;
  if (gate.settings.cookieSecure === 'never') return false;
  if (req) {
    if (gate.settings.trustProxy) {
      const forwarded = String(req.headers['x-forwarded-proto'] ?? '')
        .split(',')[0]
        .trim()
        .toLowerCase();
      if (forwarded) return forwarded === 'https';
    }
    if (req.socket?.encrypted) return true;
  }
  let protocol;
  try {
    protocol = gate.ctx.webServer?.protocol;
  } catch {
    protocol = undefined;
  }
  if (protocol === 'https:') return true;
  // No request in hand (status readouts, startup log): fall back to the address
  // the host publishes, which is all that is known at that point.
  return req ? false : /^https:\/\//i.test(effectivePublicUrl(gate));
}

/**
 * Best-effort client address. Used for rate limiting and audit only.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @returns address text.
 */
function clientIp(gate, req) {
  if (gate.settings.trustProxy) {
    const forwarded = req.headers['x-forwarded-for'];
    const first = Array.isArray(forwarded) ? forwarded[0] : forwarded;
    if (typeof first === 'string' && first.trim()) return first.split(',')[0].trim();
  }
  return req.socket?.remoteAddress ?? 'unknown';
}

/**
 * Whether this request is a browser navigation that should see the page.
 * @param req - HTTP request.
 * @param method - upper-cased method.
 * @returns true for a document GET/HEAD.
 */
function isDocumentRequest(req, method) {
  if (method !== 'GET' && method !== 'HEAD') return false;
  const accept = String(req.headers.accept ?? '');
  return accept.includes('text/html') || accept === '' || accept === '*/*';
}

/**
 * Append one Set-Cookie without dropping cookies set by other plugins.
 * @param res - HTTP response.
 * @param value - serialized cookie.
 */
function appendCookie(res, value) {
  if (typeof res.appendHeader === 'function') {
    res.appendHeader('set-cookie', value);
    return;
  }
  const previous = res.getHeader('set-cookie');
  const list = previous === undefined ? [] : Array.isArray(previous) ? previous : [String(previous)];
  res.setHeader('set-cookie', [...list, value]);
}

/**
 * Send a JSON refusal.
 * @param res - HTTP response.
 * @param status - status code.
 * @param body - JSON-serializable body.
 */
function sendJson(res, status, body) {
  const text = JSON.stringify(body);
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'cache-control': 'no-store',
    'content-length': Buffer.byteLength(text),
  });
  res.end(text);
}

/**
 * Send a redirect.
 * @param res - HTTP response.
 * @param location - target URL.
 */
function redirect(res, location) {
  res.writeHead(303, { location, 'cache-control': 'no-store', 'content-length': 0 });
  res.end();
}

/**
 * Send an HTML document.
 * @param res - HTTP response.
 * @param status - status code.
 * @param html - document text.
 */
function sendHtml(res, status, html) {
  const body = Buffer.from(html, 'utf8');
  res.writeHead(status, {
    'content-type': 'text/html; charset=utf-8',
    'cache-control': 'no-store',
    'content-length': body.length,
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
    'x-frame-options': 'DENY',
    'content-security-policy':
      "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
  });
  res.end(body);
}

/**
 * Read a request body up to a size cap.
 * @param req - HTTP request.
 * @param limit - maximum bytes.
 * @returns the body text.
 */
async function readBody(req, limit) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) throw new Error('body too large');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

/**
 * Restrict a post-login target to a same-origin path.
 * @param value - candidate from a query or form field.
 * @returns a safe path, or ''.
 */
function safeNext(value) {
  if (typeof value !== 'string' || !value.startsWith('/')) return '';
  if (value.startsWith('//') || value.startsWith('/\\')) return '';
  if (value.startsWith('/__gate')) return '';
  if (/[\u0000-\u001f\\]/.test(value)) return '';
  return value;
}

/**
 * Resolve a live session from the request cookie.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @returns session id and record, or undefined.
 */
function authenticate(gate, req) {
  const cookies = parseCookies(req.headers.cookie);
  const payload = unseal(gate.key, cookies[gate.settings.cookieName]);
  if (!payload || typeof payload.sid !== 'string') return undefined;
  const record = gate.store.session(payload.sid);
  if (!record) return undefined;
  if (payload.u !== record.user) return undefined;
  if (Number(record.exp) <= Date.now()) return undefined;
  return { id: payload.sid, record };
}

/**
 * Write the session cookie.
 * @param gate - gate instance.
 * @param res - HTTP response.
 * @param session - session id, user and expiry.
 */
function writeSessionCookie(gate, res, session, req) {
  const value = seal(gate.key, { sid: session.id, u: session.user, iat: session.issuedAt, exp: session.exp });
  appendCookie(
    res,
    serializeCookie(gate.settings.cookieName, value, {
      maxAgeSeconds: Math.floor((session.exp - Date.now()) / 1000),
      secure: secureCookies(gate, req),
      sameSite: 'Lax',
    }),
  );
}

/**
 * Extend a session that is close to expiry.
 * @param gate - gate instance.
 * @param res - HTTP response.
 * @param session - authenticated session.
 */
function renewIfNeeded(gate, res, session, req) {
  const now = Date.now();
  const remaining = Number(session.record.exp) - now;
  if (remaining > gate.settings.renewBeforeDays * DAY_MS) return;
  const exp = now + gate.settings.sessionDays * DAY_MS;
  gate.store.saveSession(session.id, { ...session.record, exp, seen: now });
  writeSessionCookie(gate, res, {
    id: session.id,
    user: session.record.user,
    issuedAt: session.record.created,
    exp,
  }, req);
}

/**
 * Forget a rate-limit bucket once it ages out.
 * @param gate - gate instance.
 */
function pruneAttempts(gate) {
  if (gate.state.attempts.size < 512) return;
  const now = Date.now();
  const windowMs = gate.settings.windowMinutes * 60_000;
  for (const [key, value] of gate.state.attempts) {
    if (value.lockedUntil <= now && now - value.last > windowMs) gate.state.attempts.delete(key);
  }
}

/**
 * Whether this address or account pair is locked out.
 * @param gate - gate instance.
 * @param ip - client address.
 * @param user - account name.
 * @returns true when locked.
 */
function isLocked(gate, ip, user) {
  const now = Date.now();
  for (const key of [ip, `${ip}|${user}`]) {
    const bucket = gate.state.attempts.get(key);
    if (bucket && bucket.lockedUntil > now) return true;
  }
  return false;
}

/**
 * Record a failed attempt, locking the bucket when it exceeds the threshold.
 * @param gate - gate instance.
 * @param ip - client address.
 * @param user - account name.
 */
function noteFailure(gate, ip, user) {
  const now = Date.now();
  const windowMs = gate.settings.windowMinutes * 60_000;
  for (const key of [ip, `${ip}|${user}`]) {
    const bucket = gate.state.attempts.get(key) ?? { count: 0, last: now, lockedUntil: 0 };
    if (now - bucket.last > windowMs && bucket.lockedUntil <= now) bucket.count = 0;
    bucket.count += 1;
    bucket.last = now;
    if (bucket.count >= gate.settings.maxFailures) {
      bucket.lockedUntil = now + gate.settings.lockMinutes * 60_000;
      bucket.count = 0;
      gate.store.audit({ event: 'lockout', ip, user, minutes: gate.settings.lockMinutes });
    }
    gate.state.attempts.set(key, bucket);
  }
  pruneAttempts(gate);
}

/**
 * Clear failure counters after a successful sign-in.
 * @param gate - gate instance.
 * @param ip - client address.
 * @param user - account name.
 */
function clearFailures(gate, ip, user) {
  gate.state.attempts.delete(ip);
  gate.state.attempts.delete(`${ip}|${user}`);
}

/**
 * The login URL for one request.
 * @param gate - gate instance.
 * @param url - parsed request URL.
 * @returns path with the next target.
 */
function loginUrl(gate, url) {
  const next = safeNext(url.pathname === '/' ? '' : `${url.pathname}${url.search}`);
  return next ? `/__gate/login?next=${encodeURIComponent(next)}` : '/__gate/login';
}

/**
 * The launch URL browsers must visit once so the official layer mints its own
 * cookie.
 *
 * Collected entries are read lazily and not at emit time: the official
 * authentication plugin appends its tokenized entry in the same emit, and the
 * order of listeners is not ours to choose.
 * @param gate - gate instance.
 * @returns the absolute launch URL, or '' when none was advertised yet.
 */
function currentLaunchUrl(gate) {
  if (gate.settings.launchUrl) return gate.settings.launchUrl;
  // Newest advertisement first: after a restart the token rotates and the
  // older scans carry dead tokens.
  for (const scan of [...gate.state.launchScans].reverse()) {
    for (const entry of scan.entries) {
      if (!entry || typeof entry.url !== 'string') continue;
      let parsed;
      try {
        parsed = new URL(entry.url, scan.baseUrl);
      } catch {
        continue;
      }
      if (!parsed.searchParams.has('token')) continue;
      return parsed.toString();
    }
  }
  return '';
}

/**
 * The request's own origin, as the browser sees it.
 * @param req - HTTP request.
 * @returns `scheme://authority`, or '' when the host header is missing.
 */
function requestOrigin(req) {
  const host = String(req.headers['x-forwarded-host'] ?? req.headers.host ?? '')
    .split(',')[0]
    .trim();
  if (!host) return '';
  const forwarded = String(req.headers['x-forwarded-proto'] ?? '')
    .split(',')[0]
    .trim();
  const proto = forwarded || (req.socket?.encrypted ? 'https' : 'http');
  return `${proto}://${host}`;
}

/**
 * The launch URL rewritten onto the request's own origin.
 *
 * The host advertises the address users type into a phone (`--public-url`), but
 * the desktop app is a WKWebView parked on `127.0.0.1:<port>`. Handing that
 * window the public URL makes the shell treat it as an external link and open
 * Safari instead — the window then looks frozen on the sign-in page, because
 * nothing navigates. Same origin, same path, same token: only the authority
 * differs, and the token is bound to the listener, not to the host name.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @returns the same-origin launch URL, or the unmodified one when the request
 *   carries no usable host.
 */
function originLaunchUrl(gate, req) {
  const launch = currentLaunchUrl(gate);
  if (!launch) return '';
  const origin = requestOrigin(req);
  if (!origin) return launch;
  let parsed;
  try {
    parsed = new URL(launch);
  } catch {
    return launch;
  }
  const base = new URL(origin);
  // Same authority: the advertised URL is already the one the browser used, and
  // it knows the real scheme. A tunnel forwards plain HTTP without
  // `x-forwarded-proto`, so deriving the scheme here would downgrade HTTPS to
  // HTTP and re-mint the cookie on the wrong origin.
  if (base.host === parsed.host) return launch;
  return `${base.origin}${parsed.pathname}${parsed.search}`;
}

/**
 * Complain once when a launch URL is needed but the host never advertised one,
 * where the operator can actually see the reason.
 * @param gate - gate instance.
 */
function warnMissingLaunch(gate) {
  if (gate.state.warnedLaunch) return;
  gate.state.warnedLaunch = true;
  gate.ctx.logger?.warn?.(
    'dshx-auth-gate: no launch URL advertised by the host (is --public-url set?). Users stay signed in to the gate, but the official cookie must be minted once by opening the tokenized entry URL, or launchUrl must be set in config.',
  );
}

/**
 * Run the downstream chain, converting a downstream 401 into a silent
 * re-mint: the browser is bounced through the launch URL once, the official
 * plugin issues its cookie, and the user sees the app without any prompt.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param next - waterfall continuation.
 * @returns the continuation promise.
 */
function passThroughWithHeal(gate, req, res, next) {
  // Mobile clients get the vendored mobile document; the rewrite sits on the
  // response, so the desktop path is byte-identical to what the app sent.
  attachMobileInjection(req, res, {
    enabled: gate.settings.mobileAdaptation,
    fontScale: gate.settings.mobileFontScale,
  });
  const launch = currentLaunchUrl(gate);
  if (!launch || (req.method !== 'GET' && req.method !== 'HEAD')) {
    if (!launch) warnMissingLaunch(gate);
    return next();
  }

  const original = res.writeHead;
  let healed = false;
  res.writeHead = function patchedWriteHead(status, ...rest) {
    res.writeHead = original;
    if (!healed && Number(status) === 401 && isDocumentRequest(req, req.method ?? 'GET')) {
      healed = true;
      gate.store.audit({ event: 'heal', ip: clientIp(gate, req), path: req.url });
      // The downstream handler already prepared a 401 body and will keep
      // writing it. Finish the redirect with the real methods first, then make
      // the response inert so those late writes cannot throw and take the host
      // process down.
      const realEnd = res.end.bind(res);
      original.call(res, 303, { location: originLaunchUrl(gate, req) || launch, 'cache-control': 'no-store', 'content-length': 0 });
      realEnd();
      res.writeHead = () => res;
      res.write = () => true;
      res.end = () => res;
      res.setHeader = () => res;
      res.removeHeader = () => undefined;
      return res;
    }
    return original.call(res, status, ...rest);
  };
  return next();
}

/**
 * Render the sign-in page, minting a CSRF token when the browser has none.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param url - parsed request URL.
 * @param session - current session, or undefined.
 */
function serveLogin(gate, req, res, url, session) {
  const next = safeNext(url.searchParams.get('next') ?? '');
  if (session) {
    redirect(res, next || '/');
    return;
  }
  const lang = url.searchParams.get('lang') === 'en' ? 'en' : 'zh';
  const cookies = parseCookies(req.headers.cookie);
  let csrf = cookies.dshx_gate_csrf;
  if (!csrf || csrf.length < 16) {
    csrf = randomToken(24);
    appendCookie(
      res,
      serializeCookie('dshx_gate_csrf', csrf, {
        maxAgeSeconds: 3600,
        secure: secureCookies(gate, req),
        httpOnly: true,
        sameSite: 'Strict',
      }),
    );
  }
  const errorParam = url.searchParams.get('e');
  const error = errorParam === 'credentials' || errorParam === 'locked' || errorParam === 'request' ? errorParam : '';
  sendHtml(
    res,
    200,
    renderLoginPage({
      lang,
      csrf,
      next,
      error,
      hasUsers: Object.keys(gate.store.users()).length > 0,
      title: gate.settings.pageTitle,
      dataDir: gate.dataDir,
    }),
  );
}

/**
 * Verify credentials and start a session.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 */
async function serveLoginSubmit(gate, req, res) {
  const type = String(req.headers['content-type'] ?? '');
  if (!type.includes('application/x-www-form-urlencoded')) {
    redirect(res, '/__gate/login?e=request');
    return;
  }
  let body;
  try {
    body = await readBody(req, BODY_LIMIT);
  } catch {
    redirect(res, '/__gate/login?e=request');
    return;
  }
  const form = new URLSearchParams(body);
  const csrf = form.get('csrf') ?? '';
  const cookieCsrf = parseCookies(req.headers.cookie).dshx_gate_csrf ?? '';
  const next = safeNext(form.get('next') ?? '');
  const ip = clientIp(gate, req);
  const username = (form.get('username') ?? '').trim();
  const password = form.get('password') ?? '';

  if (!cookieCsrf || !safeEqualText(csrf, cookieCsrf)) {
    gate.store.audit({ event: 'login', ok: false, reason: 'csrf', ip });
    redirect(res, '/__gate/login?e=request');
    return;
  }
  if (isLocked(gate, ip, username)) {
    gate.store.audit({ event: 'login', ok: false, reason: 'locked', ip, user: username });
    redirect(res, '/__gate/login?e=locked');
    return;
  }

  const record = gate.store.user(username);
  // Run the KDF even for unknown accounts so response time does not reveal
  // which names exist.
  let ok = false;
  if (record) ok = verifyPassword(password, record);
  else verifyPassword(password, gate.state.dummyRecord);

  if (!record || !ok) {
    noteFailure(gate, ip, username);
    gate.store.audit({ event: 'login', ok: false, reason: 'credentials', ip, user: username });
    redirect(res, `/__gate/login?e=credentials${next ? `&next=${encodeURIComponent(next)}` : ''}`);
    return;
  }

  clearFailures(gate, ip, username);
  const now = Date.now();
  const exp = now + gate.settings.sessionDays * DAY_MS;
  const id = randomToken(32);
  const ua = String(req.headers['user-agent'] ?? '');
  const session = {
    user: username,
    device: deviceId([ua, String(req.headers['accept-language'] ?? '')]),
    ua: ua.slice(0, 300),
    ip,
    created: now,
    seen: now,
    exp,
  };
  gate.store.saveSession(id, session);
  writeSessionCookie(gate, res, { id, user: username, issuedAt: now, exp }, req);
  gate.store.audit({ event: 'login', ok: true, ip, user: username, device: session.device });

  // Prefer the launch URL: this also mints the official cookie in the same
  // round trip, so the app opens without a second bounce. Rewritten onto this
  // request's origin so a desktop window stays on its own loopback address
  // instead of being handed to the system browser as an external link.
  const launch = originLaunchUrl(gate, req);
  if (!launch) warnMissingLaunch(gate);
  redirect(res, launch || next || '/');
}

/**
 * Sign out: revoke the session and clear our cookie.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param session - current session, or undefined.
 */
function serveLogout(gate, req, res, session) {
  if (session) {
    gate.store.revokeSession(session.id);
    gate.store.audit({ event: 'logout', ip: clientIp(gate, req), user: session.record.user });
  }
  appendCookie(
    res,
    serializeCookie(gate.settings.cookieName, '', {
      maxAgeSeconds: 0,
      secure: secureCookies(gate, req),
      sameSite: 'Lax',
    }),
  );
  redirect(res, '/__gate/login');
}

/**
 * List or revoke sessions for the signed-in account.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param url - parsed request URL.
 * @param method - upper-cased method.
 * @param session - current session.
 */
async function serveSessions(gate, req, res, url, method, session) {
  const user = session.record.user;
  const mine = Object.entries(gate.store.sessions()).filter(([, value]) => value.user === user);
  if (method === 'GET') {
    sendJson(res, 200, {
      sessions: mine.map(([id, value]) => ({
        id,
        current: id === session.id,
        device: value.device,
        ip: value.ip,
        created: new Date(value.created).toISOString(),
        seen: new Date(value.seen).toISOString(),
        exp: new Date(value.exp).toISOString(),
        agent: value.ua,
      })),
    });
    return;
  }
  if (method !== 'POST') {
    sendJson(res, 405, { error: 'method_not_allowed' });
    return;
  }
  const form = new URLSearchParams(await readBody(req, BODY_LIMIT).catch(() => ''));
  const target = form.get('id') ?? '';
  if (!target || !mine.some(([id]) => id === target)) {
    sendJson(res, 404, { error: 'unknown_session' });
    return;
  }
  gate.store.revokeSession(target);
  gate.store.audit({ event: 'revoke', ip: clientIp(gate, req), user, session: target });
  sendJson(res, 200, { revoked: target });
}

/**
 * Route everything under /__gate/.
 * @param gate - gate instance.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param url - parsed request URL.
 * @param method - upper-cased method.
 */
async function serveGateRoute(gate, req, res, url, method) {
  const session = authenticate(gate, req);
  switch (url.pathname) {
    case '/__gate/login':
      if (method === 'POST') await serveLoginSubmit(gate, req, res);
      else if (method === 'GET' || method === 'HEAD') serveLogin(gate, req, res, url, session);
      else sendJson(res, 405, { error: 'method_not_allowed' });
      return;
    case '/__gate/logout':
      if (method !== 'POST') {
        sendJson(res, 405, { error: 'method_not_allowed' });
        return;
      }
      serveLogout(gate, req, res, session);
      return;
    case '/__gate/sessions':
      if (!session) {
        sendJson(res, 401, { error: 'unauthorized' });
        return;
      }
      await serveSessions(gate, req, res, url, method, session);
      return;
    case '/__gate/health':
      sendJson(res, 200, {
        ok: true,
        users: Object.keys(gate.store.users()).length,
        sessions: Object.keys(gate.store.sessions()).length,
        launch: Boolean(currentLaunchUrl(gate)),
      });
      return;
    default:
      sendJson(res, 404, { error: 'not_found' });
  }
}

/**
 * Install the gate.
 * @param ctx - plugin context.
 * @param config - plugin config.
 */
export function apply(ctx, config) {
  const base = settingsFrom(config);
  const dir = resolveDataDir(base.dataDir);
  // Runtime settings win over the install-time config: they are what the
  // settings page writes, and dataDir is excluded because it decides where this
  // very file lives.
  const settings = settingsFrom({ ...base, ...readSettingsFile(dir) });
  const store = new GateStore(dir);

  let key;
  try {
    key = store.secret();
  } catch (error) {
    ctx.logger?.error?.(
      `dshx-auth-gate: cannot read or create the signing key in ${dir}; the gate stays OFF and the official token layer alone protects this listener: ${error instanceof Error ? error.message : String(error)}`,
    );
    return;
  }

  const gate = {
    ctx,
    settings,
    store,
    key,
    dataDir: dir,
    // Read once, then kept current by the settings page: a gate with no accounts
    // cannot authorize anyone, so it must not touch the request at all —
    // shipped inside the app it would otherwise lock the owner out of their own
    // window the moment it is embedded. Creating an account is the opt-in, and
    // dropping the last one disarms it again.
    armed: Object.keys(store.users()).length > 0,
    state: {
      launchScans: [],
      attempts: new Map(),
      // A throwaway record so unknown accounts cost the same KDF time.
      dummyRecord: hashPassword(randomToken(24)),
    },
  };
  activeGate = gate;

  if (!gate.armed) {
    ctx.logger?.warn?.(
      `dshx-auth-gate: no account yet, gate is OFF (requests pass through). Create one in 设置 → 远程设置, or with: dshx-gate useradd <name> --data-dir ${dir}`,
    );
  }

  // The settings page talks to this route, so it is registered even while the
  // gate is disarmed — otherwise the page could never create the first account.
  registerAdmin(ctx, {
    store,
    settings,
    dir,
    key,
    describe: (req) => ({
      on: gate.armed,
      launch: currentLaunchUrl(gate),
      protocol: gate.ctx.webServer?.protocol ?? '',
      secureCookies: secureCookies(gate, req),
      // What the host itself publishes, so the settings page can show the
      // address a blank `publicUrl` already means instead of a made-up example.
      advertised: advertisedUrl(gate),
      effectivePublicUrl: effectivePublicUrl(gate),
    }),
    // Persist first, then mutate in place: every request path reads
    // `gate.settings` fresh, so a saved value is live on the very next request.
    save(patch) {
      writeSettingsFile(dir, { ...readSettingsFile(dir), ...patch });
      Object.assign(gate.settings, patch);
      gate.store.audit({ event: 'settings', keys: Object.keys(patch) });
    },
    changed() {
      gate.armed = Object.keys(store.users()).length > 0;
    },
  });

  // Keep the array itself: the official authentication plugin appends its
  // tokenized entry during this same emit, so the contents are only complete
  // after every listener ran.
  ctx.on('webserver/entry-url', (baseUrl, entries) => {
    if (typeof baseUrl !== 'string' || !Array.isArray(entries)) return;
    if (gate.state.launchScans.some((scan) => scan.baseUrl === baseUrl && scan.entries === entries)) return;
    gate.state.launchScans = [
      ...gate.state.launchScans.slice(-3),
      { baseUrl, entries },
    ];
  });

  ctx.on('webserver/request', async (req, res, next) => {
    // A disarmed gate is invisible: no redirects, no 401s, and no mobile
    // rewrite either, since there is nobody to authorize.
    if (!gate.armed) {
      await next();
      return;
    }
    let url;
    try {
      url = new URL(req.url ?? '/', 'http://gate.invalid');
    } catch {
      url = new URL('/', 'http://gate.invalid');
    }
    const method = (req.method ?? 'GET').toUpperCase();

    // The admin API is served by a webServer route with `auth: 'required'`:
    // hand the request on so the official token layer decides, instead of
    // answering 404 from the gate's own page routes.
    if (url.pathname === ADMIN_PATH || url.pathname.startsWith(`${ADMIN_PATH}/`)) {
      await next();
      return;
    }
    if (url.pathname === '/__gate' || url.pathname.startsWith('/__gate/')) {
      await serveGateRoute(gate, req, res, url, method);
      return;
    }
    // The official token exchange must reach its own handler.
    if (url.searchParams.has('token')) {
      await next();
      return;
    }
    const session = authenticate(gate, req);
    if (session) {
      renewIfNeeded(gate, res, session, req);
      const seen = Date.now();
      if (seen - Number(session.record.seen) > 3_600_000) {
        gate.store.saveSession(session.id, { ...session.record, seen });
      }
      await passThroughWithHeal(gate, req, res, next);
      return;
    }
    if (settings.allowPaths.includes(url.pathname)) {
      await next();
      return;
    }
    if (isDocumentRequest(req, method)) {
      redirect(res, loginUrl(gate, url));
      return;
    }
    sendJson(res, 401, { error: 'unauthorized', login: '/__gate/login' });
  });

  ctx.on('webserver/upgrade', (req, socket, head, peer, next) => {
    if (!gate.armed) return next();
    let url;
    try {
      url = new URL(req.url ?? '/', 'http://gate.invalid');
    } catch {
      url = new URL('/', 'http://gate.invalid');
    }
    if (url.searchParams.has('token') || authenticate(gate, req)) return next();
    socket.write('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
    socket.destroy();
  });

  if (gate.armed) {
    ctx.logger?.info?.(
      `dshx-auth-gate: active, ${Object.keys(store.users()).length} account(s), ${settings.sessionDays}-day sessions, secure cookies ${secureCookies(gate) ? 'on' : 'off'}, state in ${dir}`,
    );
  }
  // The launch URL is resolved lazily from whatever the host advertised, so
  // nothing to check here; a missing one is reported on first real need.
}
