#!/bin/sh
# Install the gate into a DSH profile's node_modules and register its bundle.
#
#   ./scripts/install-into-profile.sh                      # profile "web", ~/.dsh
#   ./scripts/install-into-profile.sh --profile web --dsh-home /root/.dsh
#   ./scripts/install-into-profile.sh --link               # symlink, for development
#
# A bundle must be resolvable as a package: a `file:` or directory name in the
# profile's package.json would surface as a file:// directory import, which ESM
# refuses. So the package is copied (or symlinked) into the profile's
# node_modules and registered in `dsh.profile.bundles`. Note it is deliberately
# *not* declared in `dependencies`: a `link:./node_modules/<self>` entry makes
# pnpm move the directory into node_modules/.ignored and delete it on the next
# `dsh plugin ...` run, after which boot fails with
# `cannot resolve profile bundle "dshx-auth-gate"`.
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

// 不要把 `link:./node_modules/dshx-auth-gate` 写进 dependencies：那是个指向
// 自己的 link，pnpm（= `dsh plugin add/remove` 背后跑的东西）在
// `linkDirectDepsOfProject` 阶段会把实体目录移进 node_modules/.ignored 并删掉，
// 之后 dsh 启动就报 `cannot resolve profile bundle "dshx-auth-gate"`。
//
// 直接落盘的实体目录本身不带 dependencies 条目时，pnpm 是不动的（实测
// install / install --frozen-lockfile / add / remove 四种操作都不碰），所以这里
// 只顺手清掉早期版本可能留下的自指 link，不加新条目。
const selfLink = 'link:./node_modules/dshx-auth-gate';
if (manifest.dependencies && manifest.dependencies['dshx-auth-gate'] === selfLink) {
  delete manifest.dependencies['dshx-auth-gate'];
}

manifest.dsh ??= {};
manifest.dsh.profile ??= {};
const bundles = (manifest.dsh.profile.bundles ??= []);
if (!bundles.includes('dshx-auth-gate')) bundles.push('dshx-auth-gate');

const tmp = `${file}.tmp-${process.pid}`;
writeFileSync(tmp, `${JSON.stringify(manifest, null, 2)}\n`);
chmodSync(tmp, 0o644);
renameSync(tmp, file);
console.log(`registered dshx-auth-gate in ${file}`);

// `node_modules/.modules.yaml` 里指向我们这份目录的 hoistedLocations 记录也要清掉：
// 留着它，pnpm 下次会判定该位置过期并重建整个 node_modules，实体目录随之消失。
const modulesFile = join(dir, 'node_modules', '.modules.yaml');
try {
  const modules = JSON.parse(readFileSync(modulesFile, 'utf8'));
  const held = modules.hoistedLocations ?? {};
  let touched = false;
  for (const [key, places] of Object.entries(held)) {
    if (!key.startsWith('dshx-auth-gate@')) continue;
    if (!Array.isArray(places)) continue;
    if (!places.includes('node_modules/dshx-auth-gate')) continue;
    delete held[key];
    touched = true;
  }
  if (touched) {
    modules.hoistedLocations = held;
    const modulesTmp = `${modulesFile}.tmp-${process.pid}`;
    writeFileSync(modulesTmp, `${JSON.stringify(modules, null, 2)}\n`);
    renameSync(modulesTmp, modulesFile);
    console.log(`pruned stale hoistedLocations in ${modulesFile}`);
  }
} catch {
  // 没有这个文件 / 不是 JSON：交给 App 的 embed 自愈逻辑，不在这里猜
}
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
