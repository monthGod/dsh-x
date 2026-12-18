#!/bin/bash
# 终验：硬休眠（卸页面 + 停 dsh），看稳态内存
set -u
PORT="${1:-18820}"
BIN=./target/release/dsh-x
LOG=/tmp/dsh-x-final.log; : > "$LOG"
snap() { ps -ax -o pid=,comm= | grep -E "com\.apple\.WebKit\.(WebContent|GPU|Networking)" | awk '{print $1}' | sort -u; }
rss() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' '; }
BEFORE=$(snap)
env DSH_X_PORT=$PORT DSH_X_AUTOHIDE_SECS=20 DSH_X_HIBERNATE_SECS=15 DSH_X_HIB_MODE=hard "$BIN" >"$LOG" 2>&1 &
APP=$!
attr=(); t=0
while [ "$t" -lt 330 ]; do
  sleep 10; t=$((t+10))
  now=$(snap); new=$(comm -13 <(echo "$BEFORE") <(echo "$now") 2>/dev/null)
  [ -n "$new" ] && attr+=($new)
  attrs=$(printf '%s\n' "${attr[@]:-}" | grep -v '^$' | sort -u)
  wk=0; line=""
  for p in $attrs; do
    ps -p "$p" >/dev/null 2>&1 || continue
    r=$(rss "$p"); [ -n "$r" ] || continue
    m=$(( r / 1024 )); wk=$(( wk + m ))
    line="$line $(ps -o comm= -p $p 2>/dev/null|sed 's|.*WebKit\.||;s|\.xpc||')=${m}"
  done
  sr=$(rss $APP); sr=${sr:-0}; sr=$(( sr / 1024 ))
  NPID=$(pgrep -f "web --no-open --port $PORT" | head -1)
  nr=0; [ -n "${NPID:-}" ] && { r=$(rss "$NPID"); nr=$(( ${r:-0} / 1024 )); }
  fp=$(footprint -p "$APP" 2>/dev/null | awk -F'Footprint: ' '/Footprint:/ {split($2,a," "); print a[1] a[2]; exit}')
  printf 't=%3ss 壳RSS=%sMB(FP=%s) node=%sMB WebKit:%s | 总计=%sMB\n' "$t" "$sr" "$fp" "$nr" "$line" "$(( sr + nr + wk ))"
done
echo "--- 事件 ---"; grep -E "hibernate|hidden|wake|navigate" "$LOG" | tail -6
kill $APP 2>/dev/null; pkill -f "web --no-open --port $PORT" 2>/dev/null
