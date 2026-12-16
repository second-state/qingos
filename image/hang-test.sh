#!/usr/bin/env bash
# 运行时卡死的验收：板子的镜像在 QEMU 里开机，心跳 15 秒不变算卡住（qing.hang_secs=15）。
# 开发者模式进 shell，kill -STOP 把运行时停住（没崩、不动）。要对上：
#   每次 qinit 都看到「it hangs: killing it」，杀掉重起，运行时又起来；
#   第三次以后 qinit 停喂看门狗，30 秒内硬件重启（run.sh 带 -no-reboot，就是 QEMU 自己退了）。
#
#   image/hang-test.sh      # 要先 ARCH=arm64 image/docker/build.sh；约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
LOG=$OUT/hang.log
FIFO=$OUT/hang.fifo
STATE=$OUT/hang-state.img
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
rm -f "$STATE"; truncate -s 200M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$STATE"; rm -rf "$D"
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_DEV=1 QING_HANG_SECS=15 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null; }
wait_for() {  # 等第 $2 次「$1」，最多 $3 秒
  for _ in $(seq "$3"); do
    [ "$(clean | grep -c -- "$1")" -ge "$2" ] && return 0
    sleep 1
  done
  return 1
}
fail=
step() { if "$@"; then echo "  ok   $2（第 $3 次）"; else echo "  FAIL $2（第 $3 次）"; fail=1; fi; }
for i in 1 2 3; do
  step wait_for "type a sentence" "$i" 120
  sleep 3
  # shell 的输入输出是运行时转的：运行时一停，shell 也收不到下一句。kill 完就不管它，qinit 杀运行时时它跟着没。
  printf '/sh\n' >&3; sleep 2
  printf 'kill -STOP $(pidof qing)\n' >&3
  step wait_for "it hangs: killing it" "$i" 60
done
step wait_for "watchdog feed stopped" 1 10
gone=
for _ in $(seq 60); do kill -0 $Q 2>/dev/null || { gone=1; break; }; sleep 1; done
if [ -n "$gone" ]; then echo "  ok   停喂以后硬件重启了（QEMU 退了）"; else echo "  FAIL 停喂以后 60 秒还没重启"; fail=1; fi
kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"
clean | grep -aE "\[init\].*(heartbeat|watchdog|starting /bin/qing)" | head -12
if [ -z "$fail" ]; then echo "== 卡住会重起，重起救不回来硬件重启"; else echo "== 有一步没过，看 $LOG"; exit 1; fi
