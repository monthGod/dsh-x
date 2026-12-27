/**
 * Minimal Cookie header parsing and Set-Cookie serialization.
 * @module dshx-auth-gate/cookies
 */

/**
 * Parse a Cookie request header.
 * @param header - raw Cookie header, possibly undefined.
 * @returns name to value.
 */
export function parseCookies(header) {
  const out = {};
  if (typeof header !== 'string' || !header) return out;
  for (const segment of header.split(';')) {
    const index = segment.indexOf('=');
    if (index < 0) continue;
    const name = segment.slice(0, index).trim();
    if (!name) continue;
    const raw = segment.slice(index + 1).trim();
    try {
      out[name] = decodeURIComponent(raw);
    } catch {
      out[name] = raw;
    }
  }
  return out;
}

/**
 * Serialize one Set-Cookie value.
 * @param name - cookie name.
 * @param value - cookie value.
 * @param options - path, maxAgeSeconds, secure, httpOnly, sameSite.
 * @returns the header value.
 */
export function serializeCookie(name, value, options = {}) {
  const parts = [`${name}=${encodeURIComponent(value)}`];
  parts.push(`Path=${options.path ?? '/'}`);
  if (typeof options.maxAgeSeconds === 'number') parts.push(`Max-Age=${Math.floor(options.maxAgeSeconds)}`);
  if (options.httpOnly !== false) parts.push('HttpOnly');
  if (options.secure) parts.push('Secure');
  parts.push(`SameSite=${options.sameSite ?? 'Lax'}`);
  return parts.join('; ');
}
