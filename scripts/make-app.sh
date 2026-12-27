#!/bin/bash
# 把 DSH X 打成一个独立 .app：
#   target/dist/DSH X.app/Contents/MacOS/DSH X                 release 二进制（~1.2MB）
#   target/dist/DSH X.app/Contents/Resources/AppIcon.icns      图标
#
# 可执行文件名带空格（= 活动监视器里的进程名），引用时记得加引号。
#
# 默认**内置** plugins/dsh-deepseek-chat（fork）：包内这份是权威副本，启动时由
# src/host/embed.rs 按内容指纹装进 profile；profile 里已有同一份就一个字节
# 都不动，已有更新版本则保留用户的。想回到"插件归 dsh 自己管"的形态用 --no-embed。
#
# 用法: ./scripts/make-app.sh [--skip-build] [--embed|--no-embed]
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
APP="$ROOT/target/dist/DSH X.app"
BIN="$ROOT/target/release/dshx"
PLUGIN_SRC="$ROOT/plugins/dsh-deepseek-chat"

SKIP_BUILD=0
EMBED=1   # 默认内置 fork 插件：包内这份即权威副本
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --embed)      EMBED=1 ;;
    --no-embed)   EMBED=0 ;;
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

cp "$BIN" "$APP/Contents/MacOS/DSH X"
chmod +x "$APP/Contents/MacOS/DSH X"

# ---------------------------------------------------------------- Info.plist
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>              <string>DSH X</string>
  <key>CFBundleDisplayName</key>       <string>DSH X</string>
  <key>CFBundleExecutable</key>        <string>DSH X</string>
  <key>CFBundleIdentifier</key>        <string>dev.dshx.shell</string>
  <key>CFBundlePackageType</key>       <string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.5.3</string>
  <key>CFBundleVersion</key>           <string>7</string>
  <key>CFBundleIconFile</key>          <string>AppIcon</string>
  <key>LSMinimumSystemVersion</key>    <string>12.0</string>
  <key>NSHighResolutionCapable</key>   <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key> <true/>
  <key>LSApplicationCategoryType</key> <string>public.app-category.developer-tools</string>
  <!-- 语音输入：WKWebView 只在 Info.plist 带这条时才暴露 navigator.mediaDevices；
       缺了它页面插件会报「当前浏览器不支持录音」。camera 同理（权限处理已放行）。 -->
  <key>NSMicrophoneUsageDescription</key>
  <string>语音输入需要录音，音频只在本机识别或按所选服务发送。</string>
  <key>NSCameraUsageDescription</key>
  <string>页面请求摄像头时需要你的许可（目前只用于确认授权）。</string>
  <!-- 从 Finder 双击启动时没有终端，dsh 的 stdout 需要落在日志里 -->
  <key>LSEnvironment</key>
  <dict>
    <key>DSH_X_FROM_BUNDLE</key><string>1</string>
  </dict>
</dict>
</plist>
PLIST

# ---------------------------------------------------------------- 图标
ICON_PNG="$ROOT/assets/icon/AppIcon.png"
ICONSET="$ROOT/target/dist/AppIcon.iconset"
# App 图标：assets/AppIcon.png（1024 见方，DSH NEXT 的鲸尾标志）
# 菜单栏图标：assets/TrayIconTemplate.png(+@2x)，模板图，深浅色自动适配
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

# 菜单栏模板图：NSImage imageNamed: 会去 Contents/Resources 找
for f in TrayIconTemplate.png "TrayIconTemplate@2x.png"; do
  [ -f "$ROOT/assets/icon/$f" ] && cp "$ROOT/assets/icon/$f" "$APP/Contents/Resources/$f"
done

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
    mkdir -p "$DEST/node_modules"
    rm -rf "$DEST/node_modules/zod" "$DEST/node_modules_zod_tmp"
    # -L：pnpm 的 node_modules/zod 本身是软链，必须解引用复制，
    # 否则包里会留下一条指向 .pnpm store 的断链，xattr -cr 和签名都会报错
    cp -RL "$ZOD_SRC" "$DEST/node_modules/zod" 2>/dev/null || true
    if [ -d "$DEST/node_modules/zod" ]; then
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
# 由 DSH X.app 内置的兜底层：把 App 包内的 dsh-deepseek-chat 插进插件树。
# 只有 profile 里没有安装同名 bundle 时，DSH X 才会把本文件传给 dsh --patch。
- insert:
    - id: deepseek-chat
      name: ./dsh-deepseek-chat
YML
else
  echo "==> 跳过内置插件"
fi

# ---------------------------------------------------------------- 账号密码门
# 同样是 bundle（要走 profile 安装，不能靠 --patch 指目录）。装进去不等于启用：
# 没有账号时插件自己直通，所以不会把人锁在自己窗口外面。
GATE_SRC="$ROOT/plugins/dshx-auth-gate"
if [ "$EMBED" = 1 ] && [ -f "$GATE_SRC/package.json" ]; then
  GATE_DEST="$APP/Contents/Resources/embed/dshx-auth-gate"
  echo "==> 内置插件 dshx-auth-gate"
  mkdir -p "$GATE_DEST"
  cp -R "$GATE_SRC/lib" "$GATE_SRC/bin" "$GATE_DEST/"
  cp "$GATE_SRC/cordis.patch.yml" "$GATE_SRC/package.json" "$GATE_DEST/"
  if [ -f "$GATE_SRC/README.md" ]; then cp "$GATE_SRC/README.md" "$GATE_DEST/"; fi
  echo "    插件体积: $(du -sh "$GATE_DEST" | cut -f1)"
else
  echo "==> 跳过内置插件 dshx-auth-gate"
fi

# ---------------------------------------------------------------- 页内桥插件
# 壳启动时把它们写进 dsh --patch 的覆盖层。bridge.rs 按
# Contents/Resources/embed/<名>/index.js 找，缺一个就跳过那个插件（见
# src/host/bridge.rs 的 PLUGIN_DIRS），所以每个包都要成对拷。加新插件时
# 这里和 bridge.rs 的列表要一起加。
for NAME in dshx-workspace-drop dshx-notify cua-preview; do
  SRC="$ROOT/plugins/$NAME"
  [ -d "$SRC" ] || continue
  DEST="$APP/Contents/Resources/embed/$NAME"
  echo "==> 页内桥插件 $NAME"
  mkdir -p "$DEST"
  cp "$SRC/package.json" "$SRC/index.js" "$SRC/client.js" "$DEST/"
done

# ---------------------------------------------------------------- 签名
# 没有开发者证书就 ad-hoc 签名：本机自用足够，分发给别人需要真证书 + 公证。
echo "==> ad-hoc 签名"
codesign --force --deep --sign - "$APP" 2>&1 | sed 's/^/    /' || true
codesign --verify --deep --strict "$APP" 2>&1 | sed 's/^/    /' || echo "    (校验未通过)"

echo
echo "完成: $APP"
echo "  二进制   $(du -h "$APP/Contents/MacOS/DSH X" | cut -f1)"
echo "  整包     $(du -sh "$APP" | cut -f1)"
echo
echo "启动: open \"$APP\"   或   \"$APP/Contents/MacOS/DSH X\" 看日志"
