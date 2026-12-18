#!/bin/bash
# 深度休眠验证：drop webview 后，本 App 的 WebContent 进程多久退出？
set -u
PORT="${1:-18794}"
HIDE_AFTER="${2:-10}"
HIBERNATE_AFTER="${3:-10}"
WATCH="${4:-180}"

BIN="./target/release/dsh-x"
LOG="/tmp/dsh-x-hib.log"
: > "$LOG"

snap() { ps -ax -o pid=,comm= | grep -E "com\.apple\.WebKit\.(WebContent|GPU|Networking)" | awk '{print $1}' | sort -u; }
BEFORE=$(snap)

env DSH_X_PORT="$PORT" DSH_X_AUTOHIDE_SECS="$HIDE_AFTER" DSH_X_HIBERNATE_SECS="$HIBERNATE_AFTER" \
  "$BIN" >"$LOG" 2>&1 &
APP=$!
echo "app=$APP port=$PORT hide=${HIDE_AFTER}s hibernate=+${HIBERNATE_AFTER}s watch=${WATCH}s"

attr=()
t=0
while [ "$t" -lt "$WATCH" ]; do
  sleep 5
  t=$(( t + 5 ))
  now=$(snap)
  new=$(comm -13 <(echo "$BEFORE") <(echo "$now") 2>/dev/null)
  [ -n "$new" ] && attr+=($new)
  attrs=$(printf '%s\n' "${attr[@]:-}" | grep -v '^$' | sort -u)

  total=0
  names=""
  for p in $attrs; do
    ps -p "$p" >/dev/null 2>&1 || continue
    fp=$(footprint -p "$p" 2>/dev/null | awk -F'Footprint: ' '/Footprint:/ {split($2,a," "); print a[1] a[2]; exit}')
    names="$names $(ps -o comm= -p "$p" 2>/dev/null | sed 's|.*WebKit\.||;s|\.xpc||')=${fp}"
    m=$(echo "$fp" | awk '{n=$0; sub(/[A-Za-z]+$/,"",n); u=$0; sub(/^[0-9]+/,"",u); if(u=="KB") print int(n/1024); else if(u=="MB") print n; else if(u=="GB") print n*1024; else print 0}')
    total=$(( total + ${m:-0} ))
  done
  app_f=$(footprint -p "$APP" 2>/dev/null | awk -F'Footprint: ' '/Footprint:/ {print $2; exit}' | cut -d' ' -f1-2)
  printf 't=%3ss 壳=%s  WebKit:%s  合计=%sMB\n' "$t" "${app_f:-?}" "$names" "$total"

  if [ "$t" -gt $(( HIDE_AFTER + HIBERNATE_AFTER + 10 )) ] && [ "$total" -lt 20 ]; then
    echo "✅ WebKit 子进程已全部退出（休眠生效）"
    break
  fi
done

echo "--- 日志 ---"
grep -E "dsh-x\]" "$LOG" | tail -6
kill "$APP" 2>/dev/null
pkill -f "web --no-open --port $PORT" 2>/dev/null
