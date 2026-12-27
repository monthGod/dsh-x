/**
 * On-disk state: users, sessions, the cookie secret, and the audit trail.
 * Every write is atomic (temp file + rename) and mode 0600.
 * @module dshx-auth-gate/store
 */
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync, appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { homedir } from 'node:os';
import { randomToken } from './crypto.js';

/**
 * Resolve the data directory.
 * @param configured - explicit path from plugin config, may be empty.
 * @returns absolute directory path.
 */
export function resolveDataDir(configured) {
  if (typeof configured === 'string' && configured.trim()) return configured.trim();
  return join(homedir(), '.dsh', 'auth-gate');
}

const EMPTY_USERS = { version: 1, users: {} };
const EMPTY_SESSIONS = { version: 1, sessions: {} };

/**
 * Read a JSON file, falling back to a fresh value when absent or corrupt.
 * @param path - file path.
 * @param fallback - value used when the file does not exist.
 * @returns parsed contents.
 */
function readJson(path, fallback) {
  if (!existsSync(path)) return structuredClone(fallback);
  try {
    const parsed = JSON.parse(readFileSync(path, 'utf8'));
    return parsed && typeof parsed === 'object' ? parsed : structuredClone(fallback);
  } catch {
    // A corrupt state file must not lock the operator out silently: keep the
    // bad copy next to the original and start clean.
    try {
      renameSync(path, `${path}.corrupt-${Date.now()}`);
    } catch {
      /* ignore */
    }
    return structuredClone(fallback);
  }
}

/**
 * Write a JSON file atomically with owner-only permissions.
 * @param path - destination path.
 * @param value - JSON-serializable value.
 */
function writeJson(path, value) {
  const tmp = `${path}.tmp-${process.pid}`;
  writeFileSync(tmp, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  chmodSync(tmp, 0o600);
  renameSync(tmp, path);
  chmodSync(path, 0o600);
}

/** Users, sessions and the cookie secret, all rooted at one directory. */
export class GateStore {
  /**
   * @param dir - data directory.
   */
  constructor(dir) {
    this.dir = dir;
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    this.usersPath = join(dir, 'users.json');
    this.sessionsPath = join(dir, 'sessions.json');
    this.secretPath = join(dir, 'secret.json');
    this.auditPath = join(dir, 'audit.log');
  }

  /**
   * The HMAC key for cookies, created on first use.
   * @returns 32 secret bytes.
   */
  secret() {
    const existing = readJson(this.secretPath, { key: '' });
    if (typeof existing.key === 'string' && existing.key.length >= 32) {
      return Buffer.from(existing.key, 'base64url');
    }
    const key = randomToken(32);
    writeJson(this.secretPath, { version: 1, key, createdAt: Date.now() });
    return Buffer.from(key, 'base64url');
  }

  /**
   * All users.
   * @returns the users map.
   */
  users() {
    return readJson(this.usersPath, EMPTY_USERS).users ?? {};
  }

  /**
   * Read one user record.
   * @param name - user name.
   * @returns the record, or undefined.
   */
  user(name) {
    return this.users()[name];
  }

  /**
   * Create or replace one user's password record.
   * @param name - user name.
   * @param record - salt/hash from hashPassword.
   */
  saveUser(name, record) {
    const state = readJson(this.usersPath, EMPTY_USERS);
    const now = Date.now();
    const previous = state.users?.[name];
    state.users ??= {};
    state.users[name] = {
      ...record,
      createdAt: previous?.createdAt ?? now,
      updatedAt: now,
    };
    writeJson(this.usersPath, state);
  }

  /**
   * Delete one user and revoke every session it owns.
   * @param name - user name.
   * @returns true when the user existed.
   */
  deleteUser(name) {
    const state = readJson(this.usersPath, EMPTY_USERS);
    if (!state.users?.[name]) return false;
    delete state.users[name];
    writeJson(this.usersPath, state);
    this.revokeUser(name);
    return true;
  }

  /**
   * Every live session, pruned of expired entries.
   * @returns session id to session record.
   */
  sessions() {
    const state = readJson(this.sessionsPath, EMPTY_SESSIONS);
    const now = Date.now();
    const live = {};
    for (const [id, session] of Object.entries(state.sessions ?? {})) {
      if (session && !session.revoked && Number(session.exp) > now) live[id] = session;
    }
    return live;
  }

  /**
   * Read one session by id.
   * @param id - session id.
   * @returns the record when live, otherwise undefined.
   */
  session(id) {
    return this.sessions()[id];
  }

  /**
   * Persist one session record.
   * @param id - session id.
   * @param record - session fields.
   */
  saveSession(id, record) {
    const state = readJson(this.sessionsPath, EMPTY_SESSIONS);
    state.sessions ??= {};
    state.sessions[id] = record;
    // Drop dead entries while we are here so the file cannot grow forever.
    const now = Date.now();
    for (const [key, value] of Object.entries(state.sessions)) {
      if (!value || value.revoked || Number(value.exp) <= now) delete state.sessions[key];
    }
    writeJson(this.sessionsPath, state);
  }

  /**
   * Revoke one session id.
   * @param id - session id.
   * @returns true when a live session was revoked.
   */
  revokeSession(id) {
    const state = readJson(this.sessionsPath, EMPTY_SESSIONS);
    const session = state.sessions?.[id];
    if (!session) return false;
    session.revoked = true;
    session.revokedAt = Date.now();
    writeJson(this.sessionsPath, state);
    return true;
  }

  /**
   * Revoke every session of one user.
   * @param name - user name.
   * @returns how many sessions were revoked.
   */
  revokeUser(name) {
    const state = readJson(this.sessionsPath, EMPTY_SESSIONS);
    let count = 0;
    for (const session of Object.values(state.sessions ?? {})) {
      if (session?.user === name && !session.revoked) {
        session.revoked = true;
        session.revokedAt = Date.now();
        count += 1;
      }
    }
    if (count > 0) writeJson(this.sessionsPath, state);
    return count;
  }

  /**
   * Revoke every session.
   * @returns how many sessions were revoked.
   */
  revokeAll() {
    const state = readJson(this.sessionsPath, EMPTY_SESSIONS);
    let count = 0;
    for (const session of Object.values(state.sessions ?? {})) {
      if (session && !session.revoked) {
        session.revoked = true;
        session.revokedAt = Date.now();
        count += 1;
      }
    }
    if (count > 0) writeJson(this.sessionsPath, state);
    return count;
  }

  /**
   * Append one audit line.
   * @param entry - JSON-serializable event.
   */
  audit(entry) {
    try {
      appendFileSync(this.auditPath, `${JSON.stringify({ at: new Date().toISOString(), ...entry })}\n`, {
        mode: 0o600,
      });
    } catch {
      /* auditing must never break authentication */
    }
  }
}
