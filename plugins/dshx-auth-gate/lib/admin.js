/**
 * The `/__gate/admin` JSON API behind the "远程设置" settings page.
 *
 * Why a separate route rather than more `/__gate/*` pages: those live *inside*
 * the gate and therefore only exist while it is on, which is exactly the state
 * the operator may need to change (no account yet, or a password lost). This
 * route is registered with `auth: 'required'`, so the official token layer
 * admits it: whoever can open the app can manage the gate, and nobody else.
 *
 * Every handler is same-origin checked. The official cookie is not readable by
 * scripts, so a cross-site POST would not carry it anyway; the Origin check is
 * the belt to that suspenders and costs three lines.
 * @module dshx-auth-gate/admin
 */
import { normalizePatch } from './settings.js';
import { hashPassword, unseal } from './crypto.js';
import { parseCookies } from './cookies.js';

/** Route prefix; the client half hard-codes the same value. */
export const ADMIN_PATH = '/__gate/admin';

/** Request bodies are tiny; anything larger is a mistake or an attack. */
const BODY_LIMIT = 64 * 1024;

/** Password floor for accounts created from the page; same as the CLI's. */
const MIN_PASSWORD = 6;

/**
 * Send one JSON response.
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
 * Read a request body as UTF-8 text.
 * @param req - HTTP request.
 * @returns body text.
 */
async function readBody(req) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > BODY_LIMIT) throw new Error('请求内容过大');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

/**
 * Parse a JSON body, reusing the plain-text error style the page shows.
 * @param req - HTTP request.
 * @returns parsed object.
 */
async function readJson(req) {
  const text = await readBody(req);
  if (!text.trim()) return {};
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error('请求内容不是合法的 JSON');
  }
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('请求内容格式不对');
  return value;
}

/**
 * Whether this request may mutate gate state.
 *
 * Two independent same-origin signals: a browser always sends `Origin` on POST,
 * and a missing one from a cross-site form is impossible in practice. Requests
 * without `Origin` (curl, tests) are allowed only when no `Referer` contradicts
 * the host either.
 * @param req - HTTP request.
 * @returns true when same-origin or non-browser.
 */
function sameOrigin(req) {
  const host = String(req.headers.host ?? '');
  for (const name of ['origin', 'referer']) {
    const raw = req.headers[name];
    if (typeof raw !== 'string' || !raw) continue;
    let parsed;
    try {
      parsed = new URL(raw);
    } catch {
      return false;
    }
    if (parsed.host !== host) return false;
  }
  return true;
}

/** Characters an account name may contain. */
const NAME_CHARS = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.@-';

/**
 * Whether an account name is acceptable.
 * @param name - candidate name.
 * @returns true when every character is allowed and the length fits.
 */
function allowedName(name) {
  if (!name || name.length > 64) return false;
  for (const ch of name) if (!NAME_CHARS.includes(ch)) return false;
  return true;
}

/**
 * Translate one stored user record into what the page shows.
 * @param name - account name.
 * @param record - stored record.
 * @returns display row.
 */
function userRow(name, record) {
  return {
    name,
    createdAt: record?.createdAt ? new Date(Number(record.createdAt)).toISOString() : '',
    updatedAt: record?.updatedAt ? new Date(Number(record.updatedAt)).toISOString() : '',
  };
}

/**
 * Translate one session record into a display row.
 * @param id - session id.
 * @param record - stored record.
 * @param currentId - the caller's own session id, if known.
 * @returns display row.
 */
function sessionRow(id, record, currentId) {
  const iso = (value) => (value ? new Date(Number(value)).toISOString() : '');
  return {
    id,
    current: id === currentId,
    user: record?.user ?? '',
    device: record?.device ?? '',
    ip: record?.ip ?? '',
    agent: record?.ua ?? '',
    created: iso(record?.created),
    seen: iso(record?.seen),
    expires: iso(record?.exp),
  };
}

/**
 * Build the admin request handler.
 *
 * `api` is deliberately plain data plus two callbacks, so the handler can be
 * exercised without a DSH host.
 * @param api - gate access surface.
 * @param api.store - GateStore.
 * @param api.settings - live settings object, mutated in place on save.
 * @param api.dir - gate data directory.
 * @param api.key - cookie signing key, used to spot the caller's own session.
 * @param api.describe - returns runtime facts from a request: `(req) => {on, launch, protocol, secureCookies, advertised, effectivePublicUrl}`.
 * @param api.save - persists a settings patch and applies it live.
 * @param api.changed - recomputes derived state after accounts change.
 * @returns the handler.
 */
export function adminHandler(api) {
  /**
   * Read the caller's own gate session id, without trusting it for access.
   * @param req - HTTP request.
   * @returns session id, or ''.
   */
  const callerSession = (req) => {
    try {
      const cookies = parseCookies(req.headers.cookie);
      const payload = unseal(api.key, cookies[api.settings.cookieName]);
      return typeof payload?.sid === 'string' ? payload.sid : '';
    } catch {
      return '';
    }
  };

  /**
   * The whole page state in one round trip.
   * @param req - HTTP request.
   * @param res - HTTP response.
   */
  const getState = (req, res) => {
    const facts = api.describe(req) ?? {};
    const currentId = callerSession(req);
    const users = api.store.users();
    const sessions = api.store.sessions();
    sendJson(res, 200, {
      ok: true,
      dir: api.dir,
      settings: { ...api.settings },
      runtime: {
        on: Boolean(facts.on),
        launch: typeof facts.launch === 'string' ? facts.launch : '',
        protocol: typeof facts.protocol === 'string' ? facts.protocol : '',
        secureCookies: Boolean(facts.secureCookies),
        // The address the host publishes for itself. A blank `publicUrl`
        // setting means "use this", so the page shows it as the placeholder
        // rather than an invented example domain.
        advertised: typeof facts.advertised === 'string' ? facts.advertised : '',
        effectivePublicUrl: typeof facts.effectivePublicUrl === 'string' ? facts.effectivePublicUrl : '',
        users: Object.keys(users).length,
        sessions: Object.keys(sessions).length,
      },
      users: Object.entries(users).map(([name, record]) => userRow(name, record)),
      sessions: Object.entries(sessions)
        .map(([id, record]) => sessionRow(id, record, currentId))
        .sort((a, b) => (a.created < b.created ? 1 : -1)),
    });
  };

  /**
   * Validate + persist a settings patch and apply it to the live gate.
   * @param req - HTTP request.
   * @param res - HTTP response.
   */
  const postSettings = async (req, res) => {
    const patch = normalizePatch(await readJson(req));
    api.save(patch);
    sendJson(res, 200, { ok: true, settings: { ...api.settings } });
  };

  /**
   * Create or replace one account, or delete one.
   * @param req - HTTP request.
   * @param res - HTTP response.
   */
  const postUser = async (req, res) => {
    const body = await readJson(req);
    const name = String(body.name ?? '').trim();
    if (!allowedName(name)) {
      sendJson(res, 400, { ok: false, error: '账号名只能用字母、数字、下划线、点、@ 或连字符（1–64 字）' });
      return;
    }
    if (body.remove === true) {
      const had = api.store.deleteUser(name);
      if (!had) {
        sendJson(res, 404, { ok: false, error: '没有这个账号' });
        return;
      }
      api.store.audit({ event: 'admin-user-remove', name });
      api.changed();
      sendJson(res, 200, { ok: true, removed: name });
      return;
    }
    const password = String(body.password ?? '');
    if (password.length < MIN_PASSWORD) {
      sendJson(res, 400, { ok: false, error: `口令至少 ${MIN_PASSWORD} 位` });
      return;
    }
    if (password.length > 1024) {
      sendJson(res, 400, { ok: false, error: '口令太长' });
      return;
    }
    api.store.saveUser(name, hashPassword(password));
    api.store.audit({ event: 'admin-user-set', name });
    // Creating the first account is what arms the gate; dropping the last one
    // disarms it again. Both happen immediately, no restart.
    api.changed();
    sendJson(res, 200, { ok: true, user: name });
  };

  /**
   * Revoke one session, or every session.
   * @param req - HTTP request.
   * @param res - HTTP response.
   */
  const postSession = async (req, res) => {
    const body = await readJson(req);
    if (body.all === true) {
      const count = api.store.revokeAll();
      api.store.audit({ event: 'admin-revoke-all', count });
      sendJson(res, 200, { ok: true, revoked: count });
      return;
    }
    const id = String(body.id ?? '');
    if (!id) {
      sendJson(res, 400, { ok: false, error: '缺少会话 id' });
      return;
    }
    if (!api.store.session(id)) {
      sendJson(res, 404, { ok: false, error: '会话不存在或已过期' });
      return;
    }
    api.store.revokeSession(id);
    api.store.audit({ event: 'admin-revoke', session: id });
    sendJson(res, 200, { ok: true, revoked: 1 });
  };

  /**
   * Serve one admin request.
   * @param req - HTTP request.
   * @param res - HTTP response.
   */
  return async function handle(req, res) {
    const method = (req.method ?? 'GET').toUpperCase();
    let url;
    try {
      url = new URL(req.url ?? '/', 'http://gate.invalid');
    } catch {
      sendJson(res, 400, { ok: false, error: '请求地址无法解析' });
      return;
    }
    if (method !== 'GET' && method !== 'HEAD' && !sameOrigin(req)) {
      sendJson(res, 403, { ok: false, error: '跨站请求被拒绝' });
      return;
    }
    try {
      if (url.pathname === `${ADMIN_PATH}/state` && (method === 'GET' || method === 'HEAD')) {
        getState(req, res);
        return;
      }
      if (url.pathname === `${ADMIN_PATH}/settings` && method === 'POST') {
        await postSettings(req, res);
        return;
      }
      if (url.pathname === `${ADMIN_PATH}/user` && method === 'POST') {
        await postUser(req, res);
        return;
      }
      if (url.pathname === `${ADMIN_PATH}/session` && method === 'POST') {
        await postSession(req, res);
        return;
      }
      sendJson(res, 404, { ok: false, error: '未知的接口' });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      sendJson(res, 400, { ok: false, error: message });
    }
  };
}

/**
 * Register the admin route on the host web server.
 *
 * `auth: 'required'` is the whole access-control story: the official token layer
 * answers 401 before the handler ever runs, so only a browser that already holds
 * the app's own cookie reaches this code.
 * @param ctx - plugin context with `webServer` injected.
 * @param api - gate access surface, as for {@link adminHandler}.
 * @returns the disposer, or undefined when the host cannot register routes.
 */
export function registerAdmin(ctx, api) {
  const server = ctx.webServer;
  if (!server || typeof server.register !== 'function') return undefined;
  const dispose = server.register({
    kind: 'prefix',
    path: ADMIN_PATH,
    auth: 'required',
    handler: adminHandler(api),
  });
  if (typeof ctx.effect === 'function') ctx.effect(() => dispose, 'dshx-auth-gate: admin routes');
  return dispose;
}
