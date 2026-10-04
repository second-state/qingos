#!/usr/bin/env bash
# 开机验收：在 QEMU 里开机，串口上走一遍四件事，检查输出。
#
#   image/smoke.sh            # 跑并检查，失败退出码非零
#   KEEP=1 image/smoke.sh     # 把串口记录留在 image/out/boot.log
#
# 没有 KVM 也能跑（TCG 慢一点，开机大约 10 秒）。

set -uo pipefail
cd "$(dirname "$0")/.."
OUT=image/out
LOG=$OUT/boot.log

[ -f "$OUT/vmlinuz" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 image/build.sh" >&2; exit 2; }

# 等开机，然后一句一句喂进串口。
feed() {
  sleep "${BOOT_WAIT:-25}"
  printf '/ps\n';               sleep 2
  printf '把灯调到 30%%\n';      sleep 3
  printf '明天去北京的航班\n';     sleep 2
  printf '/b\n';                sleep 3
  printf '点一份咖啡外卖\n';      sleep 2
  printf '好\n';                sleep 2
  printf '/a\n';                sleep 3
  printf '撤销\n';              sleep 2
  printf '你刚才做了什么\n';      sleep 2
  printf '/quit\n';             sleep 6
}

feed | timeout "${TIMEOUT:-180}" image/run.sh 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | tr -d '\r' > "$LOG"

fail=0
expect() {
  if grep -qF -- "$1" "$LOG"; then
    echo "  ok   $1"
  else
    echo "  FAIL $1"; fail=1
  fi
}

echo "== 开机"
expect "[init] qing-init · PID 1"
expect "秒亮灯"
echo "== 整台机器只有我们的进程"
expect "/init"
expect "/bin/qing --config /etc/qing.toml"
expect "/bin/qing-cap light"
expect "/bin/qing-cap order"
expect "/qing/light"            # cgroup
echo "== 四件事"
expect "灯 → 30%"
expect "闪"
expect "允许吗？按 A 这一次，B 以后都行"
expect "最早一班 CA1302"
expect "确认吗？按确认键"
expect "这个得按键才算"
expect "下单了，咖啡"
expect "撤不了，已经发出去了"
expect "你按键确认的"
echo "== 关机"
expect "运行时说关机"
expect "Power down"

if [ "$fail" = 0 ]; then
  echo "== 全部通过"
  [ -n "${KEEP:-}" ] || rm -f "$LOG"
else
  echo "== 有失败，串口记录在 $LOG" >&2
fi
exit $fail
