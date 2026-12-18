#!/bin/bash
# 同时报告 RSS 与 footprint：footprint 把已压缩/换出的页也算进来，会高估休眠效果
set -u
PORT="${1:-18810}"; HIDE="${2:-10}"; HIB="${3:-10}"; WATCH="${4:-70}"
BIN="./target/release/dsh-x"
LOG=/tmp/dsh-x-mem.log; : > "$LOG"
snap() { ps -ax -o pid=,comm= | grep -E "com\.apple\.WebKit\.(WebContent|GPU|Networking)" | awk '{print $1}' | sort -u; }
rss() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' '; }
fp()  { footprint -p "$1" 2>/dev/null | awk -F'Footprint: ' '/Footprint:/ {split($2,a," "); print a[1] a[2]; exit}'; }
BEFORE=$(snap)
env DSH_X_PORT=$PORT DSH_X_AUTOHIDE_SECS=$HIDE DSH_X_HIBERNATE_SECS=$HIB "$BIN" >"$LOG" 2>&1 &
APP=$!
attr=(); t=0
while [ "$t" -lt "$WATCH" ]; do
  sleep 5; t=$((t+5))
  now=$(snap); new=$(comm -13 <(echo "$BEFORE") <(echo "$now") 2>/dev/null)
  [ -n "$new" ] && attr+=($new)
  attrs=$(printf '%s\n' "${attr[@]:-}" | grep -v '^$' | sort -u)
  tot_rss=0; tot_fp=0; line=""
  for p in $attrs; do
    ps -p "$p" >/dev/null 2>&1 || continue
    r=$(rss "$p"); [ -n "$r" ] || continue
    m=$(( r / 1024 )); tot_rss=$(( tot_rss + m ))
    line="$line $(ps -o comm= -p $p 2>/dev/null | sed 's|.*WebKit\.||;s|\.xpc||')=${m}MB"
  done
  sr=$(rss $APP); sr=${sr:-0}; sr=$(( sr / 1024 ))
  printf 't=%3ss 壳RSS=%sMB 壳FP=%s | WebKit RSS:%s | WebKit合计RSS=%sMB\n' "$t" "$sr" "$(fp $APP)" "$line" "$tot_rss"
done
echo "--- 关键事件 ---"; grep -E "hibernate|hidden|navigate" "$LOG" | tail -5
kill $APP 2>/dev/null; pkill -f "web --no-open --port $PORT" 2>/dev/null
