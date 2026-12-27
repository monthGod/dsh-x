#!/bin/sh
# Install the gate into a DSH profile's node_modules and register its bundle.
#
#   ./scripts/install-into-profile.sh                      # profile "web", ~/.dsh
#   ./scripts/install-into-profile.sh --profile web --dsh-home /root/.dsh
#   ./scripts/install-into-profile.sh --link               # symlink, for development
#
# A bundle must be resolvable as a package: a `file:` or directory name in the
# profile's package.json would surface as a file:// directory import, which ESM
# refuses. Copying into node_modules keeps the entry a plain package specifier.
set -eu

PROFILE=web
DSH_HOME=${DSH_HOME:-$HOME/.dsh}
MODE=copy

while [ $# -gt 0 ]; do
  case $1 in
    --profile) PROFILE=$2; shift 2 ;;
    --dsh-home) DSH_HOME=$2; shift 2 ;;
    --link) MODE=link; shift ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

HERE=$(cd "$(dirname "$0")/.." && pwd)
PROFILE_DIR=$DSH_HOME/profiles/$PROFILE
TARGET=$PROFILE_DIR/node_modules/dshx-auth-gate

if [ ! -d "$PROFILE_DIR" ]; then
  echo "no such profile: $PROFILE_DIR" >&2
  exit 1
fi

mkdir -p "$PROFILE_DIR/node_modules"
rm -rf "$TARGET"
if [ "$MODE" = link ]; then
  ln -s "$HERE" "$TARGET"
  echo "linked $TARGET -> $HERE"
else
  mkdir -p "$TARGET"
  PAYLOAD="package.json cordis.patch.yml lib bin"
  if [ -f "$HERE/README.md" ]; then PAYLOAD="$PAYLOAD README.md"; fi
  # shellcheck disable=SC2086 # PAYLOAD is a deliberate list of paths
  tar -C "$HERE" -cf - $PAYLOAD | tar -C "$TARGET" -xf -
  echo "installed $TARGET"
fi

PROFILE_DIR=$PROFILE_DIR node --input-type=module - <<'JS'
import { readFileSync, writeFileSync, renameSync, chmodSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.PROFILE_DIR;
const file = join(dir, 'package.json');
const manifest = JSON.parse(readFileSync(file, 'utf8'));

manifest.dependencies ??= {};
manifest.dependencies['dshx-auth-gate'] = 'link:./node_modules/dshx-auth-gate';

manifest.dsh ??= {};
manifest.dsh.profile ??= {};
const bundles = (manifest.dsh.profile.bundles ??= []);
if (!bundles.includes('dshx-auth-gate')) bundles.push('dshx-auth-gate');

const tmp = `${file}.tmp-${process.pid}`;
writeFileSync(tmp, `${JSON.stringify(manifest, null, 2)}\n`);
chmodSync(tmp, 0o644);
renameSync(tmp, file);
console.log(`registered dshx-auth-gate in ${file}`);
JS

cat <<EOS

Next:
  1. create an account (state lives in ~/.dsh/auth-gate by default):
       node "$TARGET/bin/dshx-gate.js" useradd <name>
  2. make sure the listener advertises the URL browsers use:
       dsh --profile $PROFILE --port <port> --public-url <url> --trusted-host <authority>
  3. restart that instance, then open the URL once:
       curl -s -o /dev/null -w '%{http_code}\n' <url>        # expect 303
EOS
