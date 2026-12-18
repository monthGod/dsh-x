#!/bin/bash
# P0 内存测量（v2）：用 footprint 量物理足迹（与活动监视器同源），
# 并用「启动前后 diff」把 WebKit 的 XPC 子进程归属到本 App。
#
# 用法: ./scripts/measure.sh [端口] [自动隐藏秒数] [采样间隔秒] [深度休眠秒数]
set -u
PORT="${1:-18790}"
HIDE_AFTER="${2:-40}"
STEP="${3:-15}"
HIBERNATE="${4:-}"

BIN="./target/release/dsh-x"
[ -x "$BIN" ] || BIN="./target/debug/dsh-x"
[ -x "$BIN" ] || { echo "先构建: cargo build --release" >&2; exit 1; }

LOG="/tmp/dsh-x-measure.log"
: > "$LOG"

# WebKit XPC 进程快照（启动前）
snap_webkit() {
  ps -ax -o pid=,comm= | grep -E "com\.apple\.WebKit\.(WebContent|GPU|Networking)" | awk '{print $1}' | sort -u
}
BEFORE=$(snap_webkit)

ENVARGS=(DSH_X_PORT="$PORT" DSH_X_AUTOHIDE_SECS="$HIDE_AFTER")
[ -n "$HIBERNATE" ] && ENVARGS+=(DSH_X_HIBERNATE_SECS="$HIBERNATE")
env "${ENVARGS[@]}" "$BIN" >"$LOG" 2>&1 &
APP_PID=$!
echo "app pid=$APP_PID  port=$PORT  hide_after=${HIDE_AFTER}s"

foot_mb() { # footprint 的 "Footprint:" 行，单位自适应，统一转 MB
  local num unit
  read -r num unit <<<"$(footprint -p "$1" 2>/dev/null |
    awk -F'Footprint: ' '/Footprint:/ {split($2, a, " "); print a[1], a[2]; exit}')"
  [ -z "${num:-}" ] && { echo 0; return; }
  case "$unit" in
    B)  awk -v n="$num" 'BEGIN{printf "%d", n/1048576}' ;;
    KB) awk -v n="$num" 'BEGIN{printf "%d", n/1024}' ;;
    MB) awk -v n="$num" 'BEGIN{printf "%d", n}' ;;
    GB) awk -v n="$num" 'BEGIN{printf "%d", n*1024}' ;;
    *)  echo 0 ;;
  esac
}
rss_mb() { local r; r=$(ps -o rss= -p "$1" 2>/dev/null | tr -d ' '); echo $(( ${r:-0} / 1024 )); }

AFTER_WEBKIT=""
sample() {
  local label="$1" t="$2"
  local shell_f wc_sum=0 wc_n=0 pid name fp
  shell_f=$(foot_mb "$APP_PID")

  local now
  now=$(snap_webkit)
  local newpids
  newpids=$(comm -13 <(echo "$BEFORE") <(echo "$now") 2>/dev/null)
  # 记住本 App 的 WebKit 进程，之后按 pid 继续量（避免重复 diff）
  if [ -z "$AFTER_WEBKIT" ]; then AFTER_WEBKIT="$newpids"; else
    AFTER_WEBKIT=$(printf '%s\n%s\n' "$AFTER_WEBKIT" "$newpids" | grep -v '^$' | sort -u)
  fi

  printf '\n== %s (t+%ss) ==\n' "$label" "$t"
  printf '  壳 dsh-x            : %5s MB  (footprint, pid %s)\n' "$shell_f" "$APP_PID"
  for pid in $AFTER_WEBKIT; do
    [ -d "/proc/$pid" ] 2>/dev/null || ps -p "$pid" >/dev/null 2>&1 || continue
    name=$(ps -o comm= -p "$pid" 2>/dev/null | sed 's|.*/||')
    fp=$(foot_mb "$pid")
    printf '  %-19s: %5s MB  (pid %s)\n' "${name:0:19}" "$fp" "$pid"
    wc_sum=$(( wc_sum + fp ))
    wc_n=$(( wc_n + 1 ))
  done
  printf '  WebKit 子进程(%s)    : %5s MB\n' "$wc_n" "$wc_sum"

  local dsh_pid dsh_f
  dsh_pid=$(pgrep -f "dsh.*web --no-open --port $PORT" 2>/dev/null | head -1)
  dsh_f=0
  [ -n "${dsh_pid:-}" ] && dsh_f=$(foot_mb "$dsh_pid")
  printf '  dsh (node)          : %5s MB  (pid %s)\n' "$dsh_f" "${dsh_pid:-—}"
  printf '  ---- 合计           : %5s MB\n' "$(( shell_f + wc_sum + dsh_f ))"
  printf '  (rss 参考: 壳 %s MB)\n' "$(rss_mb "$APP_PID")"
}

FIRST=$(( STEP > 12 ? 12 : STEP ))
sleep "$FIRST"
sample "页面已加载" "$FIRST"

t=$FIRST
END=$(( HIDE_AFTER + STEP * 6 ))
while [ "$t" -lt "$END" ]; do
  sleep "$STEP"
  t=$(( t + STEP ))
  if [ "$t" -le "$HIDE_AFTER" ]; then
    sample "可见" "$t"
  else
    sample "已隐藏 +$(( t - HIDE_AFTER ))s" "$t"
  fi
done

echo
echo "== 日志尾部 =="
grep -E "^\[dsh-x\]" "$LOG" | tail -8
echo
echo "== 清理 =="
kill -TERM "$APP_PID" 2>/dev/null
sleep 2
kill -9 "$APP_PID" 2>/dev/null
if pgrep -f "dsh.*web --no-open --port $PORT" >/dev/null; then
  echo "⚠️  dsh 残留（壳被 SIGTERM 直接杀掉时没能回收）"
  pkill -f "dsh.*web --no-open --port $PORT"
else
  echo "✅ dsh 已回收"
fi
