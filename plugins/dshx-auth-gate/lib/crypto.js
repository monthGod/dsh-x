/**
 * Password hashing, cookie signing and random tokens — built on node:crypto
 * only, so the plugin needs no dependency resolution from the profile.
 * @module dshx-auth-gate/crypto
 */
import {
  createHash,
  createHmac,
  randomBytes,
  scryptSync,
  timingSafeEqual,
} from 'node:crypto';

/** scrypt cost parameters. 128*N*r stays under the raised maxmem below. */
export const SCRYPT = { N: 32768, r: 8, p: 1, keylen: 32, maxmem: 96 * 1024 * 1024 };

/**
 * Encode bytes as unpadded base64url.
 * @param buffer - bytes to encode.
 * @returns base64url text.
 */
export function b64u(buffer) {
  return Buffer.from(buffer).toString('base64url');
}

/**
 * Decode base64url text.
 * @param text - encoded text.
 * @returns decoded bytes.
 */
export function unb64u(text) {
  return Buffer.from(String(text), 'base64url');
}

/**
 * Hash one password with a fresh salt.
 * @param password - plaintext password.
 * @returns the record stored in users.json.
 */
export function hashPassword(password) {
  const salt = randomBytes(16);
  const hash = scryptSync(password, salt, SCRYPT.keylen, SCRYPT);
  return {
    salt: b64u(salt),
    hash: b64u(hash),
    N: SCRYPT.N,
    r: SCRYPT.r,
    p: SCRYPT.p,
  };
}

/**
 * Verify one password against a stored record in constant time.
 * @param password - plaintext password.
 * @param record - stored salt/hash and cost parameters.
 * @returns true only when the derived key matches.
 */
export function verifyPassword(password, record) {
  if (!record || typeof record.hash !== 'string' || typeof record.salt !== 'string') return false;
  let derived;
  try {
    derived = scryptSync(password, unb64u(record.salt), SCRYPT.keylen, {
      N: Number(record.N) || SCRYPT.N,
      r: Number(record.r) || SCRYPT.r,
      p: Number(record.p) || SCRYPT.p,
      maxmem: SCRYPT.maxmem,
    });
  } catch {
    return false;
  }
  const expected = unb64u(record.hash);
  return derived.length === expected.length && timingSafeEqual(derived, expected);
}

/**
 * Sign text with HMAC-SHA256.
 * @param key - secret bytes.
 * @param text - payload text.
 * @returns signature bytes.
 */
export function sign(key, text) {
  return createHmac('sha256', key).update(text).digest();
}

/**
 * Verify an HMAC-SHA256 signature in constant time.
 * @param key - secret bytes.
 * @param text - payload text.
 * @param signature - claimed signature bytes.
 * @returns true when the signature matches.
 */
export function verifySignature(key, text, signature) {
  const expected = sign(key, text);
  const actual = Buffer.from(signature);
  return actual.length === expected.length && timingSafeEqual(actual, expected);
}

/**
 * Create a signed value shaped `v1.<payload>.<signature>`.
 * @param key - secret bytes.
 * @param payload - JSON-serializable payload.
 * @returns the cookie value.
 */
export function seal(key, payload) {
  const body = b64u(JSON.stringify(payload));
  return `v1.${body}.${b64u(sign(key, body))}`;
}

/**
 * Open a sealed value, rejecting tampering and malformed input.
 * @param key - secret bytes.
 * @param value - cookie value.
 * @returns the payload, or undefined when the value is not ours or not intact.
 */
export function unseal(key, value) {
  if (typeof value !== 'string') return undefined;
  const parts = value.split('.');
  if (parts.length !== 3 || parts[0] !== 'v1') return undefined;
  const [, body, signature] = parts;
  let raw;
  try {
    raw = unb64u(signature);
  } catch {
    return undefined;
  }
  if (!verifySignature(key, body, raw)) return undefined;
  try {
    const payload = JSON.parse(unb64u(body).toString('utf8'));
    return payload && typeof payload === 'object' ? payload : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Random URL-safe token.
 * @param bytes - entropy size.
 * @returns base64url text.
 */
export function randomToken(bytes = 32) {
  return b64u(randomBytes(bytes));
}

/**
 * Short, stable device fingerprint for the session list.
 * @param parts - strings identifying the browser.
 * @returns 16 hex characters.
 */
export function deviceId(parts) {
  return createHash('sha256').update(parts.filter(Boolean).join('\n')).digest('hex').slice(0, 16);
}

/**
 * Constant-time string comparison for tokens.
 * @param a - first string.
 * @param b - second string.
 * @returns true when both are equal.
 */
export function safeEqualText(a, b) {
  const left = Buffer.from(String(a));
  const right = Buffer.from(String(b));
  return left.length === right.length && timingSafeEqual(left, right);
}
