#!/bin/bash
# 把 dsh-x 打成一个独立 .app：
#   dist/dsh-x.app/Contents/MacOS/dsh-x                      release 二进制（~1.2MB）
#   dist/dsh-x.app/Contents/Resources/AppIcon.icns           图标（从插件 SVG 转）
#
# 默认**不**内置任何插件：插件归 dsh 自己管（dsh plugin install）。
# 加 --embed 才会把 plugins/dsh-deepseek-chat 塞进 Resources/embed/，由
# src/embed.rs 在启动时「profile 里没装才装」——那条路已实测可用，但插件本身
# 现在先下线，别默认带上。
#
# 用法: ./scripts/make-app.sh [--skip-build] [--embed]
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
APP="$ROOT/target/dist/dsh-x.app"
BIN="$ROOT/target/release/dsh-x"
PLUGIN_SRC="$ROOT/plugins/dsh-deepseek-chat"

SKIP_BUILD=0
EMBED=0   # 默认不内置任何插件：插件由用户在 dsh 里自己装
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --embed)      EMBED=1 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

export PATH="$HOME/.cargo/bin:$PATH"

if [ "$SKIP_BUILD" = 0 ]; then
  echo "==> cargo build --release"
  cargo build --release
fi
[ -x "$BIN" ] || { echo "缺少 $BIN" >&2; exit 1; }

echo "==> 组装 $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/dsh-x"
chmod +x "$APP/Contents/MacOS/dsh-x"

# ---------------------------------------------------------------- Info.plist
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>              <string>DSH-X</string>
  <key>CFBundleDisplayName</key>       <string>DSH-X</string>
  <key>CFBundleExecutable</key>        <string>dsh-x</string>
  <key>CFBundleIdentifier</key>        <string>dev.dshx.shell</string>
  <key>CFBundlePackageType</key>       <string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.5.0</string>
  <key>CFBundleVersion</key>           <string>5</string>
  <key>CFBundleIconFile</key>          <string>AppIcon</string>
  <key>LSMinimumSystemVersion</key>    <string>12.0</string>
  <key>NSHighResolutionCapable</key>   <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key> <true/>
  <key>LSApplicationCategoryType</key> <string>public.app-category.developer-tools</string>
  <!-- 从 Finder 双击启动时没有终端，dsh 的 stdout 需要落在日志里 -->
  <key>LSEnvironment</key>
  <dict>
    <key>DSH_X_FROM_BUNDLE</key><string>1</string>
  </dict>
</dict>
</plist>
PLIST

# ---------------------------------------------------------------- 图标
ICON_PNG="$ROOT/assets/AppIcon-1024.png"
ICONSET="$ROOT/target/dist/AppIcon.iconset"
if [ -f "$PLUGIN_SRC/assets/icon.svg" ]; then
  if [ ! -f "$ICON_PNG" ] || [ "$PLUGIN_SRC/assets/icon.svg" -nt "$ICON_PNG" ]; then
    echo "==> 从插件 SVG 生成图标"
    rm -rf "$ROOT/target/dist/icon-tmp" && mkdir -p "$ROOT/target/dist/icon-tmp"
    qlmanage -t -s 1024 -o "$ROOT/target/dist/icon-tmp" "$PLUGIN_SRC/assets/icon.svg" >/dev/null 2>&1
    cp "$ROOT/target/dist/icon-tmp/icon.svg.png" "$ICON_PNG"
    rm -rf "$ROOT/target/dist/icon-tmp"
  fi
fi
if [ -f "$ICON_PNG" ]; then
  rm -rf "$ICONSET" && mkdir -p "$ICONSET"
  for s in 16 32 128 256 512; do
    sips -z $s $s          "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}.png"      >/dev/null
    sips -z $((s*2)) $((s*2)) "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
  rm -rf "$ICONSET"
else
  echo "!! 没有图标，跳过（App 会用系统默认图标）"
fi

# ---------------------------------------------------------------- 内置插件
if [ "$EMBED" = 1 ] && [ -d "$PLUGIN_SRC/lib" ]; then
  DEST="$APP/Contents/Resources/embed/dsh-deepseek-chat"
  echo "==> 内置插件 dsh-deepseek-chat"
  mkdir -p "$DEST"
  # 只带 package.json 里 files 字段声明的运行时产物
  cp -R "$PLUGIN_SRC/lib" "$PLUGIN_SRC/locale" "$DEST/"
  cp "$PLUGIN_SRC/cordis.patch.yml" "$PLUGIN_SRC/package.json" "$DEST/"
  [ -f "$PLUGIN_SRC/README.md" ] && cp "$PLUGIN_SRC/README.md" "$DEST/"
  mkdir -p "$DEST/assets"
  [ -f "$PLUGIN_SRC/assets/icon.svg" ] && cp "$PLUGIN_SRC/assets/icon.svg" "$DEST/assets/"

  # 运行时唯一的第三方依赖是 zod；按 lib/index.js 的实际用法裁剪掉
  # src/（3.7MB）、v3、mini、v4-mini、类型声明与 sourcemap。
  ZOD_SRC="$PLUGIN_SRC/node_modules/zod"
  [ -d "$ZOD_SRC" ] || ZOD_SRC="$HOME/.dsh/profiles/web/node_modules/dsh-deepseek-chat/node_modules/zod"
  if [ -d "$ZOD_SRC" ]; then
    cp -R "$ZOD_SRC" "$DEST/node_modules_zod_tmp" 2>/dev/null || true
    if [ -d "$DEST/node_modules_zod_tmp" ]; then
      mkdir -p "$DEST/node_modules"
      mv "$DEST/node_modules_zod_tmp" "$DEST/node_modules/zod"
      Z="$DEST/node_modules/zod"
      rm -rf "$Z/src" "$Z/v3" "$Z/mini" "$Z/v4-mini" "$Z/locales"
      find "$Z" -name "*.d.ts" -delete
      find "$Z" -name "*.d.cts" -delete
      find "$Z" -name "*.map" -delete
    fi
  else
    echo "!! 找不到 zod，内置插件启动时会因为 import 'zod' 失败"
  fi

  echo "    插件体积: $(du -sh "$DEST" | cut -f1)"

  # 兜底用的 patch：只有 profile 里没有这个 bundle 时才会用到（src/embed.rs 决定加不加）
  cat > "$APP/Contents/Resources/embed/embed.patch.yml" <<'YML'
# 由 dsh-x.app 内置的兜底层：把 App 包内的 dsh-deepseek-chat 插进插件树。
# 只有 profile 里没有安装同名 bundle 时，dsh-x 才会把本文件传给 dsh --patch。
- insert:
    - id: deepseek-chat
      name: ./dsh-deepseek-chat
YML
else
  echo "==> 跳过内置插件"
fi

# ---------------------------------------------------------------- 签名
# 没有开发者证书就 ad-hoc 签名：本机自用足够，分发给别人需要真证书 + 公证。
echo "==> ad-hoc 签名"
codesign --force --deep --sign - "$APP" 2>&1 | sed 's/^/    /' || true
codesign --verify --deep --strict "$APP" 2>&1 | sed 's/^/    /' || echo "    (校验未通过)"

echo
echo "完成: $APP"
echo "  二进制   $(du -h "$APP/Contents/MacOS/dsh-x" | cut -f1)"
echo "  整包     $(du -sh "$APP" | cut -f1)"
echo
echo "启动: open \"$APP\"   或   \"$APP/Contents/MacOS/dsh-x\" 看日志"
