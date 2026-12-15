#!/usr/bin/env bash
# 断电的验收：x86 的镜像在 QEMU 里开机，一边让擎往状态盘上写（清单加东西、记一件事），一边在随机的时刻 kill -9 掉 QEMU（等于拔电）。
# 来回 N 次（默认 8），每次 8 到 35 秒之间断：开机、挂盘、20 秒时往启动分区写「这次启动算成功」都可能被打断。
# 最后正常开一次机，要对上：状态盘挂得上、清单和记忆读得出（里面有前几次写的）、启动分区和状态盘的文件系统检查都干净。
# 清单是 app 的数据文件；记忆在存储（SQLite）里。账本去掉以后（docs/adr/0023），每秒写 SQLite 的是记忆。
# 启动分区平时只读挂（qinit），只在记「启动成功」、升级、回出厂系统那一下换成可写；不然每次断电都留下脏标记。
#
#   image/powercut-test.sh      # 要先 image/docker/build.sh（x86，带启动分区替身）；约六分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out
N=${N:-8}
LOG=$OUT/powercut.log
export QING_STATE=$OUT/powercut-state.img QING_ESP=$OUT/powercut-esp.img
D=$(mktemp -d); cp "$OUT/qing-data.squashfs" "$D/"
rm -f "$QING_STATE"; truncate -s 300M "$QING_STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$QING_STATE"; rm -rf "$D"
cp "$OUT/qing-esp.img" "$QING_ESP"
: > "$LOG"
for i in $(seq "$N"); do
  cut=$((8 + RANDOM % 28))
  FIFO=$OUT/powercut.fifo; rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
  ( image/run.sh < "$FIFO" >> "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  ( for k in $(seq 20); do sleep 1; printf '清单加牛奶\n记住断电第%s轮第%s次\n' "$i" "$k" >&3 2>/dev/null || exit; done ) &
  sleep "$cut"
  # 拔电：QEMU 和它的子进程一起杀，不给任何机会收尾。
  pkill -9 -f "qemu-system.*$QING_STATE" 2>/dev/null; kill -9 $Q 2>/dev/null; wait $Q 2>/dev/null
  exec 3>&-; rm -f "$FIFO"
  echo "  第 $i 次：开机 $cut 秒时断电"
done
# 最后正常开一次：念清单、忘掉记的事（念出忘了几条），正常关机。
FIFO=$OUT/powercut.fifo; rm -f "$FIFO"; mkfifo "$FIFO"
FINAL=$OUT/powercut-final.log
( image/run.sh < "$FIFO" > "$FINAL" 2>&1 ) & Q=$!
exec 3>"$FIFO"; sleep 30; printf '清单上有什么\n' >&3; sleep 3; printf '忘了断电\n' >&3; sleep 3; printf '/quit\n' >&3; sleep 8
kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$FINAL" | tr -d '\r'; }
fail=
check() { if [ "$1" = 0 ]; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
clean | grep "state disk /dev/vdb mounted on /var/qing" >/dev/null; check $? "状态盘挂得上"
clean | grep "清单上.*样：.*牛奶" >/dev/null; check $? "清单里有断电前加的"
clean | grep "忘了关于断电的 [1-9]" >/dev/null; check $? "记忆里有断电前记的（存储读得出）"
# 管道里不用 grep -q：它找到就退，前面的 sed 收到 SIGPIPE，pipefail 下整条算失败。
# 「这次启动算成功」只在第一次起满 20 秒时写一次（启动项去掉计数），哪一轮都行。
sed 's/\x1b\[[0-9;]*m//g' "$LOG" "$FINAL" | grep "this start is good" >/dev/null; check $? "启动分区写得进去（这次启动算成功）"
! clean | grep -E "cannot open /var/qing|database disk image is malformed|panicked" >/dev/null; check $? "存储没坏、运行时没崩"
e2fsck -fn "$QING_STATE" >/dev/null 2>&1; check $? "状态盘文件系统检查干净"
# 按天的日志：最后那次正常关机前写了盘。断电那几次一分钟内断，多半没写，这是设计上的。
DAY=$(date -u +%F)
debugfs -R "cat /log/$DAY.log" "$QING_STATE" 2>/dev/null | grep "state disk /dev/vdb mounted on" >/dev/null; check $? "按天的日志在状态盘上（log/$DAY.log）"
TAG=qing-build:$(cat image/docker/Dockerfile image/docker/musl-cc.sh | shasum | cut -c1-12)
docker run --rm -v "$PWD:$PWD" -w "$PWD" "$TAG" fsck.vfat -n "$QING_ESP" >/dev/null 2>&1; check $? "启动分区文件系统检查干净（平时只读挂，断电不留脏标记）"
docker run --rm -v "$PWD:$PWD" -w "$PWD" "$TAG" mdir -b -i "$QING_ESP" ::/loader/entries 2>/dev/null | grep -x "::/loader/entries/qing-a.conf" >/dev/null; check $? "启动项去掉了计数（qing-a.conf）"
if [ -z "$fail" ]; then echo "== 断电 $N 次以后照样起来"; rm -f "$QING_STATE" "$QING_ESP"; else echo "== 有一项没过，看 $FINAL"; exit 1; fi
