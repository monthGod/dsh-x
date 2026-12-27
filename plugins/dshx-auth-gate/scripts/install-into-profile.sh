#!/bin/sh
# Install the gate into a DSH profile's node_modules and register its bundle.
#
#   ./scripts/install-into-profile.sh                      # profile "web", ~/.dsh
#   ./scripts/install-into-profile.sh --profile web --dsh-home /root/.dsh
#   ./scripts/install-into-profile.sh --link               # symlink, for development
#
# A bundle must be resolvable as a package: a `file:` or directory name in the
# profile's package.json would surface as a file:// directory import, which ESM
# refuses. So the package lands in the profile and is registered in
# `dsh.profile.bundles`. Layout (same one the App itself uses):
#
#   <profile>/dshx-embed/dshx-auth-gate/           the real copy
#   <profile>/node_modules/dshx-auth-gate -> ../dshx-embed/dshx-auth-gate
#   <profile>/package.json  dependencies: {"dshx-auth-gate": "link:./dshx-embed/dshx-auth-gate"}
#
# Both halves of that matter:
#   - the `dependencies` key is what makes the plugin show up in the plugin
#     manager UI (`installed` is decided by `Object.keys(dependencies)`);
#   - the target must live *outside* node_modules. `link:./node_modules/<self>`
#     points at its own location, and pnpm resolves that by moving the directory
#     into node_modules/.ignored and deleting it on the next `dsh plugin ...`
#     run, after which boot fails with `cannot resolve profile bundle`.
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
PAYLOAD=$PROFILE_DIR/dshx-embed/dshx-auth-gate
TARGET=$PROFILE_DIR/node_modules/dshx-auth-gate

if [ ! -d "$PROFILE_DIR" ]; then
  echo "no such profile: $PROFILE_DIR" >&2
  exit 1
fi

mkdir -p "$PROFILE_DIR/node_modules" "$PROFILE_DIR/dshx-embed"
rm -rf "$PAYLOAD" "$TARGET"
if [ "$MODE" = link ]; then
  ln -s "$HERE" "$PAYLOAD"
  echo "linked $PAYLOAD -> $HERE"
else
  mkdir -p "$PAYLOAD"
  FILES="package.json cordis.patch.yml lib bin"
  if [ -f "$HERE/README.md" ]; then FILES="$FILES README.md"; fi
  # shellcheck disable=SC2086 # FILES is a deliberate list of paths
  tar -C "$HERE" -cf - $FILES | tar -C "$PAYLOAD" -xf -
  echo "installed $PAYLOAD"
fi
ln -s "../dshx-embed/dshx-auth-gate" "$TARGET"
echo "linked $TARGET -> ../dshx-embed/dshx-auth-gate"

PROFILE_DIR=$PROFILE_DIR node --input-type=module - <<'JS'
import { readFileSync, writeFileSync, renameSync, chmodSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.PROFILE_DIR;
const file = join(dir, 'package.json');
const manifest = JSON.parse(readFileSync(file, 'utf8'));

// dependencies 里必须有这一条：插件管理界面的 `installed` 标记就是按它算的
// （`dsh-plugin-manager` 的 `readBundles`：只取 Object.keys(dependencies)）。
// 但值必须指向 node_modules 之外的真身目录——早期版本写的是
// `link:./node_modules/dshx-auth-gate`（指向自己），pnpm 在
// `linkDirectDepsOfProject` 阶段会把实体移进 node_modules/.ignored 并删掉，
// 之后 dsh 启动就报 `cannot resolve profile bundle "dshx-auth-gate"`。
const linkSpec = 'link:./dshx-embed/dshx-auth-gate';
manifest.dependencies ??= {};
const current = manifest.dependencies['dshx-auth-gate'];
const selfLinks = [
  'link:./node_modules/dshx-auth-gate',
  './node_modules/dshx-auth-gate',
  'file:./node_modules/dshx-auth-gate',
];
// 用户自己 `dsh plugin add dshx-auth-gate@<版本>` 装的（版本号写法）不覆盖
if (current === undefined || selfLinks.includes(current)) {
  manifest.dependencies['dshx-auth-gate'] = linkSpec;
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
