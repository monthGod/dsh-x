/**
 * Mobile web adaptation for the app pages the gate lets through.
 *
 * The styles themselves are vendored from dshweb (see `vendor/mobile.js`):
 * they are tuned against the live DSH web DOM, so re-deriving them would lose
 * device-tested fixes. This module only decides *who* gets them and performs
 * the response rewrite:
 *
 *  - a phone/tablet user agent is enough — no extra cookie, no login-time
 *    choice to keep in sync;
 *  - the rewrite happens on the way out, after the app has finished the
 *    response, so the host keeps serving plain desktop HTML to desktop.
 *
 * The app serves its HTML compressed (gzip/br/deflate), so the body is decoded,
 * rewritten, and re-encoded. Anything unexpected — an unknown coding, a body
 * over the cap, no `<html>` tag, headers already flushed — falls back to the
 * original bytes, so the gate can never break a page it does not understand.
 * @module dshx-auth-gate/remote
 */
import { brotliCompressSync, brotliDecompressSync, deflateSync, gunzipSync, gzipSync, inflateSync } from 'node:zlib';
import { MOBILE_ATTR, injectMobileHead } from './vendor/mobile.js';

/** Phone and tablet user agents. Desktop stays on its own layout. */
const MOBILE_UA = /Android|iPhone|iPad|iPod|Mobile|Tablet|Windows Phone|Silk|Kindle/i;

/** Bodies larger than this are passed through untouched. */
const MAX_INJECT_BYTES = 8 * 1024 * 1024;

/**
 * Whether this request comes from a phone or tablet.
 * @param req - HTTP request.
 * @returns true for mobile user agents.
 */
export function isMobileClient(req) {
  return MOBILE_UA.test(String(req.headers?.['user-agent'] ?? ''));
}

/**
 * Rewrite the app's desktop HTML into its mobile form.
 *
 * `injectMobileHead` adds the vendored `<style>`, the theme-color/apple metas,
 * the status-bar sync script and the iOS blur shim; the `[data-remote="mobile"]`
 * selectors those styles use need the marker on `<html>`, which is added here.
 * @param html - decoded document.
 * @param fontScale - mobile font scale in percent (100 = unchanged).
 * @returns the rewritten document, or the input when there is no `<html>`.
 */
export function injectMobileHtml(html, fontScale = 100) {
  if (!/<html[\s>]/i.test(html)) return html;
  const withHead = injectMobileHead(html, fontScale);
  return withHead.replace(/<html\b([^>]*)>/i, (all, attrs) =>
    /data-remote\s*=/i.test(attrs) ? all : `<html${attrs} ${MOBILE_ATTR}>`,
  );
}

/**
 * Decode a response body according to its `content-encoding`.
 * @param body - encoded bytes.
 * @param encoding - lower-cased `content-encoding` value.
 * @returns decoded bytes.
 */
function decode(body, encoding) {
  switch (encoding) {
    case '':
    case 'identity':
      return body;
    case 'gzip':
    case 'x-gzip':
      return gunzipSync(body);
    case 'deflate':
      return inflateSync(body);
    case 'br':
      return brotliDecompressSync(body);
    default:
      // zstd and anything the host grows into later: not ours to guess.
      throw new Error(`unsupported content-encoding ${encoding}`);
  }
}

/**
 * Re-encode a rewritten body with the client's original coding.
 * @param body - decoded bytes.
 * @param encoding - lower-cased `content-encoding` value.
 * @returns encoded bytes.
 */
function encode(body, encoding) {
  switch (encoding) {
    case '':
    case 'identity':
      return body;
    case 'gzip':
    case 'x-gzip':
      return gzipSync(body);
    case 'deflate':
      return deflateSync(body);
    case 'br':
      return brotliCompressSync(body);
    default:
      throw new Error(`unsupported content-encoding ${encoding}`);
  }
}

/**
 * Add this response's per-user-agent difference to `vary`.
 * @param res - HTTP response.
 */
function appendVary(res) {
  const current = String(res.getHeader?.('vary') ?? '');
  const parts = current
    .split(',')
    .map((part) => part.trim())
    .filter(Boolean);
  if (parts.some((part) => part.toLowerCase() === 'user-agent')) return;
  parts.push('User-Agent');
  res.setHeader?.('vary', parts.join(', '));
}

/**
 * Retire the validators the app computed for its own body and record the
 * user-agent variance, so the rewritten document is not served from a cache
 * as the desktop one.
 *
 * Node refuses header edits once the header block is committed (the host's own
 * `writeHead`/`flushHeaders` does that before the body streams), so a response
 * whose length is already fixed cannot be rewritten safely: report false and let
 * it pass untouched. A chunked response has nothing to fix — its body may still
 * be rewritten after the headers went out — and the remaining edits are best
 * effort.
 * @param res - HTTP response.
 * @returns whether the body may be replaced.
 */
function canReplaceBody(res) {
  try {
    if (res.getHeader?.('content-length') !== undefined) {
      res.removeHeader?.('content-length');
      if (res.getHeader?.('content-length') !== undefined) return false;
    }
  } catch {
    return false;
  }
  for (const name of ['etag', 'last-modified', 'content-md5']) {
    try {
      res.removeHeader?.(name);
    } catch {
      // Committed header block: the stale validator is a cache hint only.
    }
  }
  try {
    appendVary(res);
  } catch {
    // Same: the gate is a single-user listener, not a shared cache origin.
  }
  return true;
}

/**
 * Wrap one authenticated response so a mobile client receives the mobile
 * document. Non-HTML responses, HEAD requests and already-sent headers pass
 * straight through.
 * @param req - HTTP request.
 * @param res - HTTP response.
 * @param options - `fontScale` in percent; `enabled: false` disables the rewrite.
 * @returns whether the response is being observed.
 */
export function attachMobileInjection(req, res, options = {}) {
  const { fontScale = 100, enabled = true } = options;
  if (!enabled || (req.method ?? 'GET').toUpperCase() !== 'GET' || !isMobileClient(req)) return false;

  const write = res.write.bind(res);
  const end = res.end.bind(res);
  /** null = undecided, true = buffer, false = pass chunks straight through. */
  let buffering = null;
  /** @type {Buffer[]} */
  let chunks = [];
  let size = 0;

  const decided = () => {
    if (buffering !== null) return buffering;
    if (res.writableEnded) {
      buffering = false;
      return false;
    }
    const type = String(res.getHeader?.('content-type') ?? '').toLowerCase();
    buffering = type.startsWith('text/html');
    return buffering;
  };

  const push = (chunk, encoding) => {
    if (chunk === undefined || chunk === null || chunk.length === 0) return;
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, typeof encoding === 'string' ? encoding : 'utf8');
    chunks.push(buf);
    size += buf.length;
  };

  /** Hand back everything buffered so far and start empty. */
  const takeBody = () => {
    const body = Buffer.concat(chunks, size);
    chunks = [];
    size = 0;
    return body;
  };

  /**
   * Inject and send. Falls back to the original bytes on any surprise.
   * @param tail - trailing chunk handed to `end`, if any.
   * @param encoding - encoding of that chunk.
   */
  const finish = (tail, encoding) => {
    if (tail !== undefined && tail !== null && tail.length !== 0) push(tail, encoding);
    const raw = takeBody();
    // The bytes we buffered are not necessarily coded the way the header says:
    // when a compression middleware sits above this listener it has already
    // stamped `content-encoding: gzip` while handing us plain chunks, and will
    // compress once we end. Decode only what actually decodes, and re-encode
    // with whatever that turned out to be — an outer compressor sees the header
    // and skips its own pass.
    const declared = String(res.getHeader?.('content-encoding') ?? '').toLowerCase().trim();
    let out = raw;
    try {
      if (raw.length !== 0 && raw.length <= MAX_INJECT_BYTES * 2) {
        let coding = '';
        let decoded = raw;
        try {
          decoded = decode(raw, declared);
          coding = declared;
        } catch {
          decoded = raw;
          coding = '';
        }
        if (decoded.length <= MAX_INJECT_BYTES) {
          const html = decoded.toString('utf8');
          const rewritten = injectMobileHtml(html, fontScale);
          if (rewritten !== html && canReplaceBody(res)) {
            out = encode(Buffer.from(rewritten, 'utf8'), coding);
          }
        }
      }
    } catch {
      out = raw;
    }
    return out;
  };

  res.write = (chunk, encoding, callback) => {
    if (!decided()) return write(chunk, encoding, callback);
    push(chunk, encoding);
    const cb = typeof encoding === 'function' ? encoding : callback;
    if (typeof cb === 'function') cb();
    return true;
  };

  res.end = (chunk, encoding, callback) => {
    if (!decided()) return end(chunk, encoding, callback);
    const tail = typeof chunk === 'function' ? undefined : chunk;
    const cb = [encoding, callback].find((value) => typeof value === 'function');
    const body = finish(tail, typeof encoding === 'string' ? encoding : undefined);
    return end(body, cb);
  };

  return true;
}
