/**
 * Gate settings: defaults, normalization, and the file the settings page writes.
 *
 * Two layers feed the effective settings:
 *  - the cordis `config` block (baked in by the profile's patch file, fixed at
 *    install time);
 *  - `<dataDir>/settings.json`, written by the settings page at runtime.
 *
 * The file wins, so anything the operator can change in the UI is changeable
 * without editing YAML or restarting. `dataDir` is the one exception: it decides
 * where the file itself lives, so it stays install-time only.
 * @module dshx-auth-gate/settings
 */
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** File name inside the gate data directory. */
export const SETTINGS_FILE = 'settings.json';

/** Every knob, with the value used when neither layer says anything. */
export const DEFAULTS = {
  sessionDays: 30,
  renewBeforeDays: 5,
  cookieName: 'dshx_gate',
  cookieSecure: 'auto',
  trustProxy: true,
  dataDir: '',
  publicUrl: '',
  launchUrl: '',
  pageTitle: 'DeepSeek Harness',
  mobileAdaptation: true,
  mobileFontScale: 100,
  allowPaths: ['/favicon.ico'],
  maxFailures: 5,
  windowMinutes: 5,
  lockMinutes: 15,
};

/**
 * Normalize plugin config over the defaults.
 * @param config - raw plugin config (or a merged object).
 * @returns settings.
 */
export function settingsFrom(config) {
  const merged = { ...DEFAULTS, ...(config && typeof config === 'object' ? config : {}) };
  merged.sessionDays = Math.max(1, Number(merged.sessionDays) || DEFAULTS.sessionDays);
  merged.renewBeforeDays = Math.max(0, Number(merged.renewBeforeDays) || 0);
  merged.maxFailures = Math.max(1, Number(merged.maxFailures) || DEFAULTS.maxFailures);
  merged.allowPaths = Array.isArray(merged.allowPaths) ? merged.allowPaths.filter((p) => typeof p === 'string') : [];
  merged.mobileAdaptation = merged.mobileAdaptation !== false;
  merged.mobileFontScale = Math.min(Math.max(Number(merged.mobileFontScale) || DEFAULTS.mobileFontScale, 80), 160);
  return merged;
}

/**
 * Read the runtime settings file.
 * @param dir - gate data directory.
 * @returns the stored patch, or an empty object.
 */
export function readSettingsFile(dir) {
  const path = join(dir, SETTINGS_FILE);
  try {
    if (!existsSync(path)) return {};
    const parsed = JSON.parse(readFileSync(path, 'utf8'));
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

/**
 * Write the runtime settings file atomically, mode 0600.
 * @param dir - gate data directory.
 * @param value - settings patch.
 */
export function writeSettingsFile(dir, value) {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const path = join(dir, SETTINGS_FILE);
  const tmp = `${path}.tmp-${process.pid}`;
  writeFileSync(tmp, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  chmodSync(tmp, 0o600);
  renameSync(tmp, path);
  chmodSync(path, 0o600);
}

/** Field validation messages are user-facing: Chinese, like the settings page. */
function fail(message) {
  throw new Error(message);
}

/**
 * Clamp one integer field.
 * @param key - field name.
 * @param value - raw value.
 * @param min - lower bound.
 * @param max - upper bound.
 * @returns the integer.
 */
function intField(key, value, min, max) {
  const n = Number(value);
  if (!Number.isFinite(n) || !Number.isInteger(n)) fail(`${key} 必须是整数`);
  if (n < min || n > max) fail(`${key} 要在 ${min}–${max} 之间`);
  return n;
}

/**
 * Validate and normalize a settings patch coming from the UI.
 *
 * Only the keys present in the patch are checked and returned, so the caller can
 * merge them over whatever is already effective.
 * @param patch - raw patch from the request body.
 * @returns normalized subset.
 */
export function normalizePatch(patch) {
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) fail('设置内容格式不对');
  const out = {};
  for (const [key, raw] of Object.entries(patch)) {
    switch (key) {
      case 'dataDir':
        fail('数据目录只能在安装时配置');
        break;
      case 'sessionDays':
        out.sessionDays = intField('登录有效期（天）', raw, 1, 3650);
        break;
      case 'renewBeforeDays':
        out.renewBeforeDays = intField('续期阈值（天）', raw, 0, 3650);
        break;
      case 'maxFailures':
        out.maxFailures = intField('失败次数上限', raw, 1, 100);
        break;
      case 'windowMinutes':
        out.windowMinutes = intField('失败计数窗口（分钟）', raw, 1, 1440);
        break;
      case 'lockMinutes':
        out.lockMinutes = intField('锁定时长（分钟）', raw, 1, 1440);
        break;
      case 'mobileFontScale':
        out.mobileFontScale = intField('手机字号（%）', raw, 80, 160);
        break;
      case 'mobileAdaptation':
        if (typeof raw !== 'boolean') fail('手机适配只能是开或关');
        out.mobileAdaptation = raw;
        break;
      case 'trustProxy':
        if (typeof raw !== 'boolean') fail('信任代理只能是开或关');
        out.trustProxy = raw;
        break;
      case 'cookieName': {
        const value = String(raw).trim();
        if (!/^[A-Za-z0-9_.-]{1,64}$/.test(value)) fail('Cookie 名只能用字母、数字、下划线、点、连字符');
        out.cookieName = value;
        break;
      }
      case 'cookieSecure': {
        const value = String(raw).trim();
        if (value !== 'auto' && value !== 'always' && value !== 'never') fail('Cookie 安全策略只能是 auto / always / never');
        out.cookieSecure = value;
        break;
      }
      case 'pageTitle': {
        const value = String(raw).trim();
        if (!value) fail('登录页标题不能为空');
        if (value.length > 120) fail('登录页标题太长（最多 120 字）');
        out.pageTitle = value;
        break;
      }
      case 'publicUrl':
      case 'launchUrl': {
        const value = String(raw).trim();
        if (value && !/^https?:\/\//i.test(value)) fail('地址要以 http:// 或 https:// 开头');
        if (value.length > 2000) fail('地址太长');
        out[key] = value;
        break;
      }
      case 'allowPaths': {
        const list = Array.isArray(raw) ? raw : String(raw).split('\n');
        const cleaned = [];
        for (const entry of list) {
          const value = String(entry).trim();
          if (!value) continue;
          if (!value.startsWith('/')) fail(`放行路径要以 / 开头（现在是 ${value}）`);
          if (value.length > 200) fail('放行路径太长');
          if (!cleaned.includes(value)) cleaned.push(value);
        }
        if (cleaned.length > 50) fail('放行路径最多 50 条');
        out.allowPaths = cleaned;
        break;
      }
      default:
        fail(`未知设置项：${key}`);
    }
  }
  return out;
}
