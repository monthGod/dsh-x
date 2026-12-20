#!/bin/bash
# 端口认领自测：验证认领只认 `dsh.pid`/`dsh.port` 记录，不猜命令行。
#
#   ① 端口被别人占、没有记录      → 不杀
#   ② 记录在案的自己进程          → 回收
#   ③ 记录的 pid 已死（端口被占） → 不杀
#   ④ 记录端口不符                → 不杀
#
# 用临时 HOME（数据目录也在里面），不会碰真实的
# ~/Library/Application Support/DSH X，也就能随便起 nc 监听。
#
# 用法: ./scripts/port-selftest.sh [二进制路径]
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="${1:-./target/release/dshx}"
[ -x "$BIN" ] || { echo "缺少 $BIN，先 cargo build --release" >&2; exit 1; }

TMP="$(mktemp -d /tmp/dshx-port-test.XXXXXX)" || exit 1
trap 'rm -rf "$TMP"' EXIT

HOME="$TMP" DSH_X_PORT_TEST=1 DSH_X_LOG=0 "$BIN"
echo "port-selftest: 全部通过（临时 HOME=${TMP}）"
