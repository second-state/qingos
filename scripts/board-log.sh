#!/usr/bin/env bash
# 从开发机读板子的日志和系统现在的样子。只读，走控制台，不用回出厂系统。
# 口令：人在设置里设的；没设就开机随机六位，屏上（设置 → 系统）、串口上看，不进日志（ADR 0055、0080）。
#
#   QING_CODE=123456 scripts/board-log.sh            这次开机：运行时 + 内核，各最后 300 行
#   QING_CODE=123456 scripts/board-log.sh all        这次开机的全部
#   QING_CODE=123456 scripts/board-log.sh prev       上次开机的（崩了、重启了看这个；qinit 存在状态盘上）
#   QING_CODE=123456 scripts/board-log.sh days       按天存着哪几天（UTC，留三十天）
#   QING_CODE=123456 scripts/board-log.sh 2026-11-04 那一天的全部（只有 init 和运行时，没有内核的）
#   QING_CODE=123456 scripts/board-log.sh state      现在的样子：远程处理器、等着的驱动、声卡、网卡、屏、进程……
#   后面再跟一个词，只看带它的行：scripts/board-log.sh all adsp
#
# 口令是控制台的口令（板子的 qing.toml 里，或者屏上那六位）。板子不叫 qing.local 就设 QING_HOST。
set -euo pipefail
HOST=${QING_HOST:-qing.local}
CODE=${QING_CODE:?要控制台的口令：QING_CODE=六位数字 $0 ...}
case "${1:-now}" in
  now) path="/api/syslog?format=text" ;;
  all) path="/api/syslog?format=text&n=0" ;;
  prev) path="/api/syslog?prev=1&n=0" ;;
  days) path="/api/syslog?days=1" ;;
  ????-??-??) path="/api/syslog?day=$1&n=0" ;;
  state) path="/api/debug" ;;
  *) sed -n '2,13p' "$0" >&2; exit 2 ;;
esac
out=$(curl -sS -m 30 -H "X-Qing-Code: $CODE" "http://$HOST$path")
if [ -n "${2:-}" ]; then
  grep -a -i -- "$2" <<<"$out" || true
else
  printf '%s\n' "$out"
fi
