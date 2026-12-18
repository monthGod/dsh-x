#!/usr/bin/env bash
# 内存曲线采样（P4 验收 / 回归用）
#
# 口径（与方案 §8 一致）：
#   shell_fp : 壳进程 footprint —— 活动监视器的「内存」列同源，这是唯一诚实的壳数字
#   shell_rss: 壳进程 RSS —— 含共享库，虚高约 3 倍，只作参考
#   dsh      : node 侧 dsh 主进程 RSS
#   page     : 属于本 App 的 WebContent RSS（用启动前的 PID 基线做差集）
#
# 用法：
#   ./scripts/memory.sh                 # 采样 10 次，每 2s
#   ./scripts/memory.sh 30 5            # 采样 30 次，每 5s
#
# 注意：需要 dsh-x 正在运行。

set -uo pipefail

COUNT="${1:-10}"
INTERVAL="${2:-2}"

SHELL_PID="$(pgrep -f 'DSH X.app/Contents/MacOS/DSH X|release/dsh-x' | head -1 || true)"
if [[ -z "${SHELL_PID}" ]]; then
  echo "dsh-x 未运行" >&2
  exit 1
fi

PORT="${DSH_X_PORT:-18789}"

fp_of() { # $1=pid -> KB
  footprint -p "$1" 2>/dev/null \
    | awk '/Footprint:/{for(i=1;i<=NF;i++) if($i=="Footprint:"){v=$(i+1); u=$(i+2); if(u=="KB") print v; else if(u=="GB") print v*1024*1024; else print v*1024; exit}}'
}
rss_of() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' '; }

# 启动前就存在的页面进程，先记下来
BASE_WC="$(pgrep -f com.apple.WebKit.WebContent 2>/dev/null | sort | tr '\n' ' ' || true)"

printf '%-8s %10s %10s %10s %12s %10s\n' "t(s)" "shell_fp" "shell_rss" "dsh" "page(xN)" "total"
for ((i = 0; i < COUNT; i++)); do
  sfp="$(fp_of "${SHELL_PID}")"; sfp="${sfp%%.*}"; sfp=$((sfp / 1024))
  srss="$(rss_of "${SHELL_PID}")"; srss=$((srss / 1024))

  dsh=0
  for p in $(pgrep -f "dsh web --no-open --port ${PORT}" 2>/dev/null); do
    r="$(rss_of "$p")"; dsh=$((dsh + r / 1024))
  done

  page=0; pn=0
  for p in $(pgrep -f com.apple.WebKit.WebContent 2>/dev/null); do
    [[ " ${BASE_WC} " == *" ${p} "* ]] && continue
    r="$(rss_of "$p")"; page=$((page + r / 1024)); pn=$((pn + 1))
  done

  printf '%-8s %9sM %9sM %9sM %8sM(x%s) %9sM\n' \
    "$((i * INTERVAL))" "$sfp" "$srss" "$dsh" "$page" "$pn" "$((sfp + dsh + page))"

  sleep "${INTERVAL}"
done
