#!/bin/sh
# 真机检查断电睡：内存写满一块随机数，睡，醒来比哈希。在掌机的开发 shell 里跑（要开发盘的 Toybox）。
# 游戏先退出，盖子开着，屏亮着。
#
#   sh power-off-sleep-check.sh test        不断电，用看门狗重启芯片，自己醒。先跑这个
#   sh power-off-sleep-check.sh off         真断电。灯灭以后自己等够时间，按一下电源键
#   sh power-off-sleep-check.sh result      只看上一次的结果（醒不过来、重新开了机，用这个）
#
# 第二个参数是写多少 MB，不写就是空闲内存的六成。
# 结果记在 $LOG，在 TF 卡上。没有 OK 那一行就是没过。
set -u
D=/sys/kernel/qing_power_off
LOG=${LOG:-/var/qing/power-off-sleep-check.log}
T=/tmp/power-off-sleep-check
say() { echo "$*"; echo "$(date '+%F %T') $*" >> "$LOG"; sync; }
state() { say "status=$(cat $D/status) failures=$(cat $D/failures) last_sleep=$(cat $D/last_sleep) last_step=$(cat $D/last_step)"; }

mode=${1:-}
[ -r $D/status ] || { echo "内核里没有 $D：不是这一版系统"; exit 1; }
case $mode in
  result) tail -n 12 "$LOG"; state; exit 0 ;;
  test) arm=test ;;
  off) arm=1 ;;
  *) echo "用法：$0 test|off|result [MB]"; exit 1 ;;
esac
[ "$(cat $D/status)" = ready ] || { state; echo "固件说不行（见上一行），停"; exit 1; }

mb=${2:-$(awk '/^MemAvailable/ { print int($2 / 1024 * 0.6) }' /proc/meminfo)}
mkdir -p $T && mount -t tmpfs -o size=$((mb + 8))m tmpfs $T || exit 1
host=
clean() {
  rm -f $T/block; umount $T; rmdir $T
  [ -z "$host" ] || echo "${host##*/}" > "${host%/*}/bind"
}
trap clean EXIT

say "== $mode，$mb MB"
# 随机数每一位都不一样，换了位置也看得出。
dd if=/dev/urandom of=$T/block bs=1048576 count="$mb" 2>/dev/null || { say "写不满 $mb MB"; exit 1; }
before=$(sha256sum < $T/block)
say "睡前 $before"
state

# Wi‑Fi 的控制器先断开，和系统合盖时一样（qnet::radio）。
for d in /sys/bus/mmc/devices/*; do
  [ "$(cat "$d/type" 2>/dev/null)" = SDIO ] || continue
  p=$(readlink -f "$d"); p=${p%%/mmc_host/*}
  drv=$(readlink -f "$p/driver")
  echo "${p##*/}" > "$drv/unbind" && host="$drv/${p##*/}"
done

echo $arm > $D/arm || { say "固件没收下请求"; exit 1; }
rtc0=$(cat /sys/class/rtc/rtc0/since_epoch)
say "去睡"
echo mem > /sys/power/state || { say "内核没睡下去"; exit 1; }
rtc1=$(cat /sys/class/rtc/rtc0/since_epoch)

after=$(sha256sum < $T/block)
say "醒来 $after，睡了 $((rtc1 - rtc0)) 秒"
state
if [ "$before" != "$after" ]; then say "坏了：内存里的东西变了"; exit 1; fi
if [ "$(cat $D/last_sleep)" != power-off ]; then say "没断电：走的是普通休眠"; exit 1; fi
say "OK"
