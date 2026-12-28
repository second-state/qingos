#!/usr/bin/env bash
# 看门狗的验收：板子的镜像在 QEMU 里开机，qinit 喂模拟的看门狗（i6300esb）；开机 20 秒后停喂（qing.watchdog_stop）。
# 看门狗到点硬件重启。run.sh 带着 -no-reboot，重启就是 QEMU 自己退出。要对上三件事：
# 停喂以后 QEMU 自己退了；退之前内核没说重启、没崩（是硬件拉的，不是软件重启）；时间对得上：
# 超时 30 秒从最后一次喂算，最后一次喂在「不喂了」那句之前 10 秒以内，所以那句之后 20 到 30 秒退。
#
#   image/watchdog-test.sh      # 要先 ARCH=arm64 image/docker/build.sh；约一分半
set -uo pipefail
cd "$(dirname "$0")/.."
OUT=image/out/unoq
LOG=$OUT/watchdog.log
FIFO=$OUT/watchdog.fifo
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_WATCHDOG_STOP=20 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
stopped=; gone=
for i in $(seq 120); do
  [ -z "$stopped" ] && grep -q "watchdog feed stopped" "$LOG" 2>/dev/null && stopped=$(date +%s)
  if ! kill -0 $Q 2>/dev/null; then gone=$(date +%s); break; fi
  sleep 1
done
kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO"
sed 's/\x1b\[[0-9;]*m//g' "$LOG" | grep -aE "watchdog|qinit · PID 1" | head -5
if [ -z "$stopped" ] || [ -z "$gone" ]; then echo "== 没重启（停喂了吗：${stopped:-没有}），看 $LOG"; exit 1; fi
if grep -aqE "reboot: Restarting|Kernel panic|the runtime asks" "$LOG"; then echo "== QEMU 退了，可是是软件重启或者崩了，看 $LOG"; exit 1; fi
d=$((gone - stopped))
if [ "$d" -lt 18 ] || [ "$d" -gt 35 ]; then echo "== 停喂 $d 秒后才退，和超时对不上，看 $LOG"; exit 1; fi
echo "== 停喂 $d 秒后硬件重启了"
