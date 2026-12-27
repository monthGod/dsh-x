#!/usr/bin/env node
/**
 * Operate the gate from a shell: create accounts, rotate passwords, list and
 * revoke sessions. Reads the same state directory the plugin uses.
 */
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline/promises';
import { stdin, stdout } from 'node:process';
import { GateStore, resolveDataDir } from '../lib/store.js';
import { hashPassword } from '../lib/crypto.js';

/**
 * Shortest password the CLI accepts. Deliberately low so an operator can pick a
 * throwaway phrase for a LAN-only box; the gate still locks an identity after
 * repeated failures, so a weak password is slow to guess but not safe for a
 * public host. Anything reachable from the internet deserves 12+ characters.
 */
const MIN_PASSWORD_LENGTH = 6;

/**
 * Print usage.
 */
function usage() {
  stdout.write(`dshx-gate — operate the DSH web password gate

Usage:
  dshx-gate useradd <name>       create an account (prompts for a password)
  dshx-gate passwd <name>        rotate one account's password
  dshx-gate userdel <name>       delete an account and revoke its sessions
  dshx-gate users                list accounts
  dshx-gate sessions             list live sessions
  dshx-gate revoke <id>          revoke one session
  dshx-gate revoke --user <name> revoke every session of one account
  dshx-gate revoke --all         revoke every session
  dshx-gate status               show gate state

Options:
  --data-dir <path>   state directory (default ~/.dsh/auth-gate)
  --password-stdin    read the password from stdin instead of prompting
`);
}

/**
 * Parse argv into a command, positionals and flags.
 * @param argv - process arguments after the script name.
 * @returns the parsed invocation.
 */
function parse(argv) {
  const out = { dataDir: '', passwordStdin: false, all: false, user: '', rest: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--data-dir') out.dataDir = argv[++i] ?? '';
    else if (arg.startsWith('--data-dir=')) out.dataDir = arg.slice(11);
    else if (arg === '--password-stdin') out.passwordStdin = true;
    else if (arg === '--all') out.all = true;
    else if (arg === '--user') out.user = argv[++i] ?? '';
    else if (arg === '-h' || arg === '--help') out.rest.unshift('help');
    else out.rest.push(arg);
  }
  return out;
}

/**
 * Read a password without echoing it.
 * @param prompt - text shown before input.
 * @returns the entered password.
 */
async function askHidden(prompt) {
  if (!stdin.isTTY) {
    const chunks = [];
    for await (const chunk of stdin) chunks.push(chunk);
    return Buffer.concat(chunks).toString('utf8').split('\n')[0];
  }
  stdout.write(prompt);
  stdin.setRawMode(true);
  stdin.resume();
  return new Promise((resolve) => {
    let value = '';
    const onData = (chunk) => {
      for (const char of chunk.toString('utf8')) {
        if (char === '\r' || char === '\n') {
          stdin.setRawMode(false);
          stdin.pause();
          stdin.off('data', onData);
          stdout.write('\n');
          resolve(value);
          return;
        }
        if (char === '\u0003') {
          stdin.setRawMode(false);
          stdout.write('\n');
          process.exit(130);
        }
        if (char === '\u007f' || char === '\b') {
          if (value.length > 0) {
            value = value.slice(0, -1);
            stdout.write('\b \b');
          }
          continue;
        }
        value += char;
        stdout.write('*');
      }
    };
    stdin.on('data', onData);
  });
}

/**
 * Read a password, asking twice when prompting interactively.
 * @param options - parsed invocation.
 * @returns the chosen password.
 */
async function readPassword(options) {
  if (options.passwordStdin) {
    const chunks = [];
    for await (const chunk of stdin) chunks.push(chunk);
    return Buffer.concat(chunks).toString('utf8').split('\n')[0];
  }
  const first = await askHidden('Password: ');
  if (first.length < MIN_PASSWORD_LENGTH) {
    stdout.write(`Password must be at least ${MIN_PASSWORD_LENGTH} characters.\n`);
    process.exit(1);
  }
  const second = await askHidden('Repeat password: ');
  if (first !== second) {
    stdout.write('Passwords do not match.\n');
    process.exit(1);
  }
  return first;
}

/**
 * Format a timestamp for the terminal.
 * @param value - epoch milliseconds.
 * @returns local, minute-precision text.
 */
function when(value) {
  const date = new Date(Number(value));
  return Number.isNaN(date.getTime()) ? '?' : date.toLocaleString();
}

/**
 * Run one command.
 * @returns process exit code.
 */
async function main() {
  const options = parse(process.argv.slice(2));
  const [command, name] = options.rest;
  if (!command || command === 'help') {
    usage();
    return command ? 0 : 1;
  }
  const store = new GateStore(resolveDataDir(options.dataDir));

  switch (command) {
    case 'useradd':
    case 'passwd': {
      if (!name) {
        stdout.write('Missing account name.\n');
        return 1;
      }
      if (command === 'useradd' && store.user(name)) {
        stdout.write(`Account ${name} already exists; use "dshx-gate passwd ${name}".\n`);
        return 1;
      }
      if (command === 'passwd' && !store.user(name)) {
        stdout.write(`No such account: ${name}\n`);
        return 1;
      }
      const password = await readPassword(options);
      if (password.length < MIN_PASSWORD_LENGTH) {
        stdout.write(`Password must be at least ${MIN_PASSWORD_LENGTH} characters.\n`);
        return 1;
      }
      store.saveUser(name, hashPassword(password));
      if (command === 'passwd') store.revokeUser(name);
      store.audit({ event: command, user: name, via: 'cli' });
      stdout.write(
        command === 'passwd'
          ? `Password updated for ${name}; its sessions were revoked.\n`
          : `Account ${name} created.\n`,
      );
      return 0;
    }
    case 'userdel': {
      if (!name) {
        stdout.write('Missing account name.\n');
        return 1;
      }
      if (!store.deleteUser(name)) {
        stdout.write(`No such account: ${name}\n`);
        return 1;
      }
      store.audit({ event: 'userdel', user: name, via: 'cli' });
      stdout.write(`Account ${name} deleted and its sessions revoked.\n`);
      return 0;
    }
    case 'users': {
      const users = store.users();
      const names = Object.keys(users);
      if (names.length === 0) {
        stdout.write('No account yet. Create one with: dshx-gate useradd <name>\n');
        return 0;
      }
      for (const key of names) {
        stdout.write(`${key}\tcreated ${when(users[key].createdAt)}\n`);
      }
      return 0;
    }
    case 'sessions': {
      const list = store.sessions();
      const entries = Object.entries(list);
      if (entries.length === 0) {
        stdout.write('No live session.\n');
        return 0;
      }
      for (const [id, session] of entries) {
        stdout.write(
          `${id}\t${session.user}\t${session.ip}\tseen ${when(session.seen)}\texpires ${when(session.exp)}\n`,
        );
      }
      return 0;
    }
    case 'revoke': {
      if (options.all) {
        const count = store.revokeAll();
        store.audit({ event: 'revoke-all', count, via: 'cli' });
        stdout.write(`Revoked ${count} session(s).\n`);
        return 0;
      }
      if (options.user) {
        const count = store.revokeUser(options.user);
        store.audit({ event: 'revoke-user', user: options.user, count, via: 'cli' });
        stdout.write(`Revoked ${count} session(s) of ${options.user}.\n`);
        return 0;
      }
      const target = name ?? options.rest[1];
      if (!target) {
        stdout.write('Missing session id. See "dshx-gate sessions".\n');
        return 1;
      }
      store.revokeSession(target);
      store.audit({ event: 'revoke', session: target, via: 'cli' });
      stdout.write(`Revoked ${target}.\n`);
      return 0;
    }
    case 'status': {
      const users = Object.keys(store.users()).length;
      const sessions = Object.keys(store.sessions()).length;
      stdout.write(`state dir: ${store.dir}\naccounts: ${users}\nlive sessions: ${sessions}\n`);
      try {
        readFileSync(store.secretPath);
        stdout.write('signing key: present\n');
      } catch {
        stdout.write('signing key: not created yet (the plugin creates it on first boot)\n');
      }
      return 0;
    }
    default:
      usage();
      return 1;
  }
}

main().then(
  (code) => process.exit(code),
  (error) => {
    stdout.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  },
);
