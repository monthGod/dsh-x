/**
 * End-to-end exercise of the gate against a fake webServer: no DSH host
 * needed, so this runs anywhere Node 22 runs.
 *
 *   node test/smoke.mjs
 */
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { apply } from '../lib/index.js';
import { hashPassword } from '../lib/crypto.js';
import { GateStore, resolveDataDir } from '../lib/store.js';
import { parseCookies } from '../lib/cookies.js';
import { gunzipSync, gzipSync } from 'node:zlib';

const LAUNCH = 'http://127.0.0.1:3280/?token=test-launch-token';
const dir = mkdtempSync(join(tmpdir(), 'dshx-gate-'));
const store = new GateStore(resolveDataDir(dir));
store.saveUser('alice', hashPassword('correct horse battery'));

/** Collect handlers registered on the fake context. */
const handlers = {};
const logger = {
  info: () => {},
  warn: () => {},
  error: (message) => {
    throw new Error(`gate logged an error: ${message}`);
  },
};
/** Routes registered through `webServer.register`, keyed by path. */
const routes = new Map();
const ctx = {
  webServer: {
    protocol: 'http:',
    register(route) {
      routes.set(route.path, route);
      return () => routes.delete(route.path);
    },
  },
  logger,
  on(name, handler) {
    (handlers[name] ??= []).push(handler);
    return () => {};
  },
};

apply(ctx, { dataDir: dir, publicUrl: 'http://127.0.0.1:3280', cookieSecure: 'never', maxFailures: 3 });

for (const handler of handlers['webserver/entry-url'] ?? []) {
  handler('http://127.0.0.1:3280/', [{ label: 'dsh web', url: LAUNCH, open: true }]);
}

/** Minimal ServerResponse stand-in. */
function makeRes() {
  const headers = {};
  const cookies = [];
  return {
    statusCode: 0,
    headers,
    body: '',
    writeHead(status, extra) {
      this.statusCode = status;
      for (const [key, value] of Object.entries(extra ?? {})) headers[key.toLowerCase()] = value;
      return this;
    },
    setHeader(key, value) {
      headers[key.toLowerCase()] = value;
    },
    getHeader(key) {
      return headers[key.toLowerCase()];
    },
    appendHeader(key, value) {
      if (key.toLowerCase() === 'set-cookie') cookies.push(value);
      else headers[key.toLowerCase()] = value;
    },
    write() {
      throw new Error('smoke: downstream wrote a chunk instead of end()');
    },
    removeHeader(key) {
      delete headers[key.toLowerCase()];
    },
    end(body) {
      const raw = Buffer.isBuffer(body) ? body : Buffer.from(body === undefined ? '' : String(body));
      this.raw = raw;
      this.body = raw.toString('utf8');
      this.ended = true;
    },
    get cookies() {
      return cookies;
    },
  };
}

/** Minimal IncomingMessage stand-in. */
function makeReq({ method = 'GET', url = '/', headers = {}, body = '' } = {}) {
  const req = Readable.from(body ? [Buffer.from(body)] : []);
  req.method = method;
  req.url = url;
  req.headers = { host: '127.0.0.1:3280', ...headers };
  req.socket = { remoteAddress: '203.0.113.9' };
  return req;
}

/**
 * Drive one request through the gate.
 * @param options - request facts and downstream behaviour.
 * @returns the response and whether downstream ran.
 */
async function run(options = {}, gateHandlers = handlers) {
  const req = makeReq(options);
  const res = makeRes();
  let downstream = false;
  const next = async () => {
    downstream = true;
    if (options.downstream) await options.downstream(res);
  };
  for (const handler of gateHandlers['webserver/request']) await handler(req, res, next);
  return { res, downstream };
}

/**
 * Drive one request into the admin route the way the host web server would,
 * after `auth: 'required'` already admitted the caller.
 * @param route - registered route.
 * @param options - request facts.
 * @returns the response.
 */
async function callAdmin(route, options = {}) {
  const req = makeReq(options);
  const res = makeRes();
  await route.handler(req, res);
  return res;
}

const results = [];
const check = (label, fn) => {
  try {
    fn();
    results.push(`PASS ${label}`);
  } catch (error) {
    results.push(`FAIL ${label}: ${error.message}`);
    process.exitCode = 1;
  }
};

// 1. An anonymous navigation is redirected to the sign-in page and never
//    reaches the app.
{
  const { res, downstream } = await run({ url: '/', headers: { accept: 'text/html' } });
  check('anonymous document → /__gate/login', () => {
    assert.equal(res.statusCode, 303);
    assert.equal(res.headers.location, '/__gate/login');
    assert.equal(downstream, false);
  });
}

// 2. An anonymous API call is refused with JSON, not an HTML redirect.
{
  const { res, downstream } = await run({ url: '/api/session', headers: { accept: 'application/json' } });
  check('anonymous api → 401 json', () => {
    assert.equal(res.statusCode, 401);
    assert.equal(JSON.parse(res.body).error, 'unauthorized');
    assert.equal(downstream, false);
  });
}

// 3. The sign-in page renders and mints a CSRF cookie.
let csrf = '';
{
  const { res } = await run({ url: '/__gate/login', headers: { accept: 'text/html' } });
  check('login page renders with csrf', () => {
    assert.equal(res.statusCode, 200);
    assert.match(res.body, /name="csrf" value="[A-Za-z0-9_-]{16,}"/);
    assert.match(res.body, /Stay signed in|无需重输/);
    const csrfCookie = res.cookies.find((value) => value.startsWith('dshx_gate_csrf='));
    assert.ok(csrfCookie, 'csrf cookie missing');
    csrf = parseCookies(csrfCookie)['dshx_gate_csrf'];
  });
}

// 4. A wrong password is rejected and counted.
const form = (extra) =>
  new URLSearchParams({ csrf, next: '', username: 'alice', password: 'wrong-password', ...extra }).toString();
{
  const { res } = await run({
    method: 'POST',
    url: '/__gate/login',
    headers: { 'content-type': 'application/x-www-form-urlencoded', cookie: `dshx_gate_csrf=${csrf}` },
    body: form({}),
  });
  check('wrong password → e=credentials', () => {
    assert.equal(res.statusCode, 303);
    assert.match(res.headers.location, /e=credentials/);
    assert.equal(res.cookies.length, 0);
  });
}

// 5. The correct password issues our 30-day cookie and hands the browser to
//    the launch URL so the official cookie is minted in the same trip.
let sessionCookie = '';
{
  const { res } = await run({
    method: 'POST',
    url: '/__gate/login',
    headers: { 'content-type': 'application/x-www-form-urlencoded', cookie: `dshx_gate_csrf=${csrf}` },
    body: form({ password: 'correct horse battery' }),
  });
  check('correct password → 303 launch + session cookie', () => {
    assert.equal(res.statusCode, 303);
    assert.equal(res.headers.location, LAUNCH);
    const cookie = res.cookies.find((value) => value.startsWith('dshx_gate='));
    assert.ok(cookie, 'session cookie missing');
    sessionCookie = cookie.split(';')[0];
    assert.match(cookie, /HttpOnly/);
    assert.match(cookie, /Path=\//);
    const maxAge = Number(/Max-Age=(\d+)/.exec(cookie)?.[1] ?? 0);
    assert.ok(maxAge > 29 * 86400 && maxAge <= 30 * 86400, `30-day max-age, got ${maxAge}`);
  });
}

// 6. A signed-in navigation passes straight through to the app.
{
  const { res, downstream } = await run({
    url: '/',
    headers: { accept: 'text/html', cookie: sessionCookie },
    downstream: async (response) => {
      response.writeHead(200, { 'content-type': 'text/html' });
      response.end('<html>app</html>');
    },
  });
  check('signed-in document passes through', () => {
    assert.equal(downstream, true);
    assert.equal(res.statusCode, 200);
    assert.equal(res.body, '<html>app</html>');
  });
}

// 7. When the official layer still answers 401 (first visit on this device, or
//    an expired official cookie), the gate silently re-mints it.
{
  const { res, downstream } = await run({
    url: '/',
    headers: { accept: 'text/html', cookie: sessionCookie },
    downstream: async (response) => {
      response.writeHead(401, { 'cache-control': 'no-store' });
      response.end('unauthorized');
    },
  });
  check('official 401 → 303 launch (silent heal)', () => {
    assert.equal(downstream, true);
    assert.equal(res.statusCode, 303);
    assert.equal(res.headers.location, LAUNCH);
  });
}

// 8. A forged cookie is not accepted.
{
  const { res } = await run({ url: '/', headers: { accept: 'text/html', cookie: 'dshx_gate=v1.eyJzaWQiOiJ4In0.forged' } });
  check('forged cookie → login', () => {
    assert.equal(res.statusCode, 303);
    assert.equal(res.headers.location, '/__gate/login');
  });
}

// 9. WebSocket upgrades need the cookie too.
{
  let answered = '';
  const socket = {
    write: (text) => {
      answered += text;
    },
    destroy: () => {},
  };
  let delegated = false;
  for (const handler of handlers['webserver/upgrade']) {
    handler(makeReq({ url: '/api/remote.mux' }), socket, Buffer.alloc(0), undefined, async () => {
      delegated = true;
    });
  }
  check('anonymous upgrade → 401', () => {
    assert.equal(delegated, false);
    assert.match(answered, /^HTTP\/1\.1 401/);
  });
}

// 10. Repeated failures lock the account/address pair out.
{
  for (let i = 0; i < 3; i += 1) {
    await run({
      method: 'POST',
      url: '/__gate/login',
      headers: { 'content-type': 'application/x-www-form-urlencoded', cookie: `dshx_gate_csrf=${csrf}` },
      body: form({ password: 'still-wrong' }),
    });
  }
  const { res } = await run({
    method: 'POST',
    url: '/__gate/login',
    headers: { 'content-type': 'application/x-www-form-urlencoded', cookie: `dshx_gate_csrf=${csrf}` },
    body: form({ password: 'correct horse battery' }),
  });
  check('lockout after repeated failures', () => {
    assert.match(res.headers.location, /e=locked/);
  });
}

// 11. Sessions are listed and revocable from the app.
{
  const { res } = await run({ url: '/__gate/sessions', headers: { accept: 'application/json', cookie: sessionCookie } });
  check('sessions list', () => {
    assert.equal(res.statusCode, 200);
    const body = JSON.parse(res.body);
    assert.equal(body.sessions.length, 1);
    assert.equal(body.sessions[0].current, true);
  });
}

// 12. Phones get the vendored mobile document; desktops stay byte-identical.
{
  const iphone = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1';
  const page = '<html lang="zh"><head><meta name="viewport" content="width=device-width, initial-scale=1"></head><body><div id="root"></div></body></html>';
  const mobile = await run({
    url: '/',
    headers: { accept: 'text/html', cookie: sessionCookie, 'user-agent': iphone },
    downstream: async (res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', etag: '"abc"', 'content-length': Buffer.byteLength(page) });
      res.end(page);
    },
  });
  check('mobile: style injected', () => {
    assert.match(mobile.res.body, /<style id="dshweb-mobile">/);
    assert.match(mobile.res.raw.toString('utf8'), /data-remote="mobile"/);
    assert.match(mobile.res.body, /viewport-fit=cover/);
    assert.match(mobile.res.body, /dshweb-ios-blur-fix/);
  });
  check('mobile: stale validators dropped', () => {
    assert.equal(mobile.res.headers.etag, undefined);
    assert.equal(mobile.res.headers['content-length'], undefined);
    assert.match(String(mobile.res.headers.vary), /User-Agent/);
  });

  const desktop = await run({
    url: '/',
    headers: { accept: 'text/html', cookie: sessionCookie, 'user-agent': 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Gecko/20100101 Firefox/140.0' },
    downstream: async (res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      res.end(page);
    },
  });
  check('desktop: untouched, no marker', () => {
    assert.equal(desktop.res.body, page);
    assert.equal(desktop.res.headers.vary, undefined);
  });

  const compressed = await run({
    url: '/',
    headers: { accept: 'text/html', cookie: sessionCookie, 'user-agent': iphone },
    downstream: async (res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'content-encoding': 'gzip' });
      res.end(gzipSync(Buffer.from(page, 'utf8')));
    },
  });
  check('mobile gzip: decoded, injected, re-encoded', () => {
    assert.equal(compressed.res.headers['content-encoding'], 'gzip');
    const html = gunzipSync(compressed.res.raw).toString('utf8');
    assert.match(html, /<style id="dshweb-mobile">/);
    assert.match(html, /data-remote="mobile"/);
  });

  const api = await run({
    url: '/api/mobile-json-probe',
    headers: { accept: 'application/json', cookie: sessionCookie, 'user-agent': iphone },
    downstream: async (res) => {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end('{"ok":true}');
    },
  });
  check('mobile json: untouched', () => assert.equal(api.res.body, '{"ok":true}'));
}

// 13. The settings page talks to /__gate/admin, which the host admits with
//     `auth: 'required'` before this code runs.
const admin = routes.get('/__gate/admin');
check('admin route registered behind host auth', () => {
  assert.ok(admin, 'admin route missing');
  assert.equal(admin.kind, 'prefix');
  assert.equal(admin.auth, 'required');
});

const state = JSON.parse((await callAdmin(admin, { url: '/__gate/admin/state', headers: { cookie: sessionCookie } })).body);
check('admin state lists settings, accounts, sessions', () => {
  assert.equal(state.ok, true);
  assert.equal(state.settings.sessionDays, 30);
  assert.equal(state.settings.dataDir, dir);
  assert.equal(state.runtime.on, true);
  assert.equal(state.users.length, 1);
  assert.equal(state.users[0].name, 'alice');
  assert.equal(state.sessions.length, 1);
  assert.equal(state.sessions[0].current, true);
});

{
  const res = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/settings',
    headers: { 'content-type': 'application/json', cookie: sessionCookie },
    body: JSON.stringify({ sessionDays: 7, pageTitle: '我的 DSH', cookieSecure: 'always', allowPaths: ['/favicon.ico', '/healthz'] }),
  });
  const body = JSON.parse(res.body);
  const stored = JSON.parse(readFileSync(join(dir, 'settings.json'), 'utf8'));
  check('admin settings persist and apply live', () => {
    assert.equal(res.statusCode, 200);
    assert.equal(body.settings.sessionDays, 7);
    assert.equal(stored.sessionDays, 7);
    assert.equal(stored.pageTitle, '我的 DSH');
    assert.deepEqual(stored.allowPaths, ['/favicon.ico', '/healthz']);
  });
  // Live: the next sign-in must honour the new lifetime and the new title.
  const login = await run({ url: '/__gate/login', headers: { accept: 'text/html' } });
  check('saved settings are live without restart', () => {
    assert.match(login.res.body, /我的 DSH/);
    // The remember-me box follows sessionDays: positive means it is offered.
    assert.match(login.res.body, /无需重输|Stay signed in/);
  });
}

{
  const res = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/settings',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ bogus: 1 }),
  });
  check('admin rejects unknown setting', () => {
    assert.equal(res.statusCode, 400);
    assert.match(JSON.parse(res.body).error, /未知设置项/);
  });
  const bad = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/settings',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ sessionDays: 0 }),
  });
  check('admin rejects out-of-range setting', () => {
    assert.equal(bad.statusCode, 400);
    assert.match(JSON.parse(bad.body).error, /登录有效期/);
  });
  const immutable = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/settings',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ dataDir: '/tmp/elsewhere' }),
  });
  check('admin refuses to move the data directory', () => {
    assert.equal(immutable.statusCode, 400);
    assert.match(JSON.parse(immutable.body).error, /安装时配置/);
  });
}

{
  const short = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/user',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name: 'bob', password: '12345' }),
  });
  check('admin refuses a short password', () => {
    assert.equal(short.statusCode, 400);
    assert.match(JSON.parse(short.body).error, /至少 6 位/);
  });
  // The floor matches the CLI: six characters is accepted, five is not.
  const floor = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/user',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name: 'carol', password: 'abcdef' }),
  });
  check('admin accepts a six-character password', () => {
    assert.equal(floor.statusCode, 200);
    const saved = JSON.parse(readFileSync(join(dir, 'users.json'), 'utf8')).users;
    assert.ok(saved.carol, 'carol was not created');
  });
  const created = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/user',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name: 'bob', password: 'a longer password' }),
  });
  const users = JSON.parse(readFileSync(join(dir, 'users.json'), 'utf8')).users;
  check('admin creates an account', () => {
    assert.equal(created.statusCode, 200);
    assert.ok(users.bob, 'bob not stored');
    assert.ok(users.bob.hash, 'password not hashed');
  });
  const removed = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/user',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name: 'bob', remove: true }),
  });
  const after = JSON.parse(readFileSync(join(dir, 'users.json'), 'utf8')).users;
  check('admin removes an account', () => {
    assert.equal(removed.statusCode, 200);
    assert.equal(after.bob, undefined);
    assert.ok(after.alice, 'alice must survive');
  });
  const crossSite = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/user',
    headers: { 'content-type': 'application/json', origin: 'https://evil.example' },
    body: JSON.stringify({ name: 'mallory', password: 'a longer password' }),
  });
  check('admin refuses cross-site writes', () => {
    assert.equal(crossSite.statusCode, 403);
    assert.match(JSON.parse(crossSite.body).error, /跨站/);
  });
}

{
  const res = await callAdmin(admin, {
    method: 'POST',
    url: '/__gate/admin/session',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ all: true }),
  });
  const live = JSON.parse(readFileSync(join(dir, 'sessions.json'), 'utf8')).sessions;
  check('admin revokes every session', () => {
    assert.equal(res.statusCode, 200);
    assert.equal(JSON.parse(res.body).revoked, 1);
    assert.ok(Object.values(live).every((session) => session.revoked), 'sessions still live');
  });
  // And the revoked cookie no longer opens the app.
  const { res: after } = await run({ url: '/', headers: { accept: 'text/html', cookie: sessionCookie } });
  check('revoked session falls back to the sign-in page', () => {
    assert.equal(after.statusCode, 303);
    assert.equal(after.headers.location, '/__gate/login');
  });
}

// 15. The host publishes its own address; a blank `publicUrl` means "use it".
//     Both sources are optional, so each is exercised separately.
{
  const dir2 = mkdtempSync(join(tmpdir(), 'dshx-gate-addr-'));
  const store2 = new GateStore(resolveDataDir(dir2));
  store2.saveUser('alice', hashPassword('correct horse battery'));
  const routes2 = new Map();
  /** Build a fake context with the given advertised address sources. */
  const makeCtx = (advertised, origin, protocol = 'http:') => ({
    webServer: {
      protocol,
      register(route) {
        routes2.set(route.path, route);
        return () => routes2.delete(route.path);
      },
      ...(origin === undefined
        ? {}
        : {
            getOrigin: () => {
              if (origin instanceof Error) throw origin;
              return origin;
            },
          }),
    },
    ...(advertised === undefined ? {} : { get: (name) => (name === 'webApp' ? { getAdvertisedUrl: () => advertised } : undefined) }),
    logger,
    on() {
      return () => {};
    },
  });
  /**
   * Apply the gate to a fresh context and read what it reports about addresses.
   * @param ctx2 - fake context.
   * @param config - extra plugin config.
   * @returns parsed admin state.
   */
  const stateFor = async (ctx2, config = {}, headers = {}) => {
    apply(ctx2, { dataDir: dir2, ...config });
    const res = await callAdmin(routes2.get('/__gate/admin'), { url: '/__gate/admin/state', headers });
    return JSON.parse(res.body);
  };

  // The web runtime advertises `--public-url` with a trailing slash.
  const viaApp = await stateFor(makeCtx('https://d.example.com/'));
  check('advertised address comes from the web runtime', () => {
    assert.equal(viaApp.runtime.advertised, 'https://d.example.com');
    assert.equal(viaApp.runtime.effectivePublicUrl, 'https://d.example.com');
    assert.equal(viaApp.settings.publicUrl, '');
  });

  // `Secure` follows the connection carrying the cookie. A plain-HTTP caller on
  // the very same host must not get one, or the browser drops it.
  const overHttps = await stateFor(makeCtx('https://d.example.com/'), {}, { 'x-forwarded-proto': 'https' });
  const overHttp = await stateFor(makeCtx('https://d.example.com/'), {}, { 'x-forwarded-proto': 'http' });
  check('secure cookies follow the request scheme, not the published address', () => {
    assert.equal(overHttps.runtime.secureCookies, true);
    assert.equal(overHttp.runtime.secureCookies, false);
  });

  // Without a web runtime the listener origin is the fallback; http keeps the
  // cookie insecure, which is correct for a plain local listener.
  const viaOrigin = await stateFor(makeCtx(undefined, 'http://127.0.0.1:3280'));
  check('advertised address falls back to the listener origin', () => {
    assert.equal(viaOrigin.runtime.advertised, 'http://127.0.0.1:3280');
    assert.equal(viaOrigin.runtime.secureCookies, false);
  });

  // A plain listener still gets Secure cookies when a proxy reports TLS.
  const proxied = await stateFor(makeCtx(undefined, 'http://127.0.0.1:3280'), {}, { 'x-forwarded-proto': 'https' });
  check('a TLS-terminating proxy flips secure cookies on', () => {
    assert.equal(proxied.runtime.secureCookies, true);
  });

  // An explicit setting always wins over what the host publishes.
  const explicit = await stateFor(makeCtx('https://d.example.com/'), { publicUrl: 'http://box.local:3280' });
  check('explicit publicUrl wins over the advertised address', () => {
    assert.equal(explicit.runtime.advertised, 'https://d.example.com');
    assert.equal(explicit.runtime.effectivePublicUrl, 'http://box.local:3280');
    assert.equal(explicit.runtime.secureCookies, false);
  });

  // An operator who pins the policy still wins over the connection.
  const forced = await stateFor(makeCtx('https://d.example.com/'), { cookieSecure: 'never' }, { 'x-forwarded-proto': 'https' });
  check('an explicit cookieSecure overrides the request scheme', () => {
    assert.equal(forced.runtime.secureCookies, false);
  });

  // Reading the origin before the listener binds throws, and that must not
  // break the settings page.
  const broken = await stateFor(makeCtx(undefined, new Error('webserver: origin read before the listener bound a port')));
  check('unreadable origin degrades to an empty advertised address', () => {
    assert.equal(broken.runtime.advertised, '');
    assert.equal(broken.runtime.effectivePublicUrl, '');
    assert.equal(broken.runtime.secureCookies, false);
  });

  rmSync(dir2, { recursive: true, force: true });
}

// 16. The reported login failure: an https public URL made every cookie
//     `Secure`, so a browser on plain http dropped the CSRF cookie and each
//     submit came back as `e=request`. The cookie must follow the connection.
{
  const dir3 = mkdtempSync(join(tmpdir(), 'dshx-gate-secure-'));
  const store3 = new GateStore(resolveDataDir(dir3));
  store3.saveUser('alice', hashPassword('correct horse battery'));
  /** Run a request through a gate whose public URL is https. */
  const loginOver = async (headers) => {
    const seen = {};
    const local = {
      webServer: {
        protocol: 'http:',
        register() {
          return () => {};
        },
      },
      logger,
      on(name, handler) {
        (seen[name] ??= []).push(handler);
        return () => {};
      },
    };
    apply(local, { dataDir: dir3, publicUrl: 'https://d.example.com', trustProxy: true });
    const req = makeReq({ url: '/__gate/login', headers: { accept: 'text/html', ...headers } });
    const res = makeRes();
    for (const handler of seen['webserver/request']) await handler(req, res, async () => {});
    const cookie = res.cookies.find((value) => value.startsWith('dshx_gate_csrf='));
    assert.ok(cookie, 'csrf cookie missing');
    return cookie;
  };
  const plain = await loginOver({});
  const tls = await loginOver({ 'x-forwarded-proto': 'https' });
  check('csrf cookie is not Secure when the page was loaded over http', () => {
    assert.doesNotMatch(plain, /;\s*Secure/i);
  });
  check('csrf cookie is Secure when the request came through TLS', () => {
    assert.match(tls, /;\s*Secure/i);
  });
  rmSync(dir3, { recursive: true, force: true });
}

rmSync(dir, { recursive: true, force: true });
process.stdout.write(`${results.join('\n')}\n${results.filter((line) => line.startsWith('PASS')).length}/${results.length} passed\n`);
