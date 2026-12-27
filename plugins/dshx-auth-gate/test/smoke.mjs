/**
 * End-to-end exercise of the gate against a fake webServer: no DSH host
 * needed, so this runs anywhere Node 22 runs.
 *
 *   node test/smoke.mjs
 */
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
import { mkdtempSync, rmSync } from 'node:fs';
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
const ctx = {
  webServer: { protocol: 'http:' },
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
async function run(options = {}) {
  const req = makeReq(options);
  const res = makeRes();
  let downstream = false;
  const next = async () => {
    downstream = true;
    if (options.downstream) await options.downstream(res);
  };
  for (const handler of handlers['webserver/request']) await handler(req, res, next);
  return { res, downstream };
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

rmSync(dir, { recursive: true, force: true });
process.stdout.write(`${results.join('\n')}\n${results.filter((line) => line.startsWith('PASS')).length}/${results.length} passed\n`);
