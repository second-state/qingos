#!/usr/bin/env bash
# 开发卡：板子没有屏、没有网、没有串口时调主线内核（码客龙 Long Mini 拆不开壳，2026-11-23）。
# 卡一直插在板子上，eMMC 上的出厂系统（Bianbu）当工具用：Mac 经 adb 让它写卡、重启。
# BROM 从卡开会卡住（11-23 没查出原因），所以卡上不写 bootinfo，BROM 照常开 eMMC 上出厂的 U-Boot。
# eMMC 启动分区的 env_k1-x.txt 末尾加了钩子（emmc-hook.txt）：U-Boot 先执行卡上的 boot.scr（devloop.cmd），
# 它开一次主线，qinit 跑满几秒存日志、重启（qing.reboot_after），回到出厂系统，再经 adb 读日志。
# 主线卡死时要人断电重开，回到的也是出厂系统。钩子写坏了开不了机：从烧录孔救（docs/handoff.md）。
#
#   devloop.sh hook             第一次：给 eMMC 的 /boot/env_k1-x.txt 加钩子（原文件备份在旁边和 Mac 上）
#   devloop.sh unhook           去掉钩子：换回备份的原文件
#   devloop.sh write <镜像>     整张卡写成开发卡（DEVLOOP=1 的 mk-sd.sh 出的 qing-musepipro.img）。卡上原来的东西全没
#   devloop.sh push <目录>      换槽 a 的 Image、initramfs.cpio.gz、k1-musepi-pro.dtb（目录里有哪样换哪样）
#   devloop.sh run [秒]         开一次主线，跑这么多秒（默认 90）回来，取日志
#   devloop.sh log              只取日志
#
# 日志放在 out/devloop/<时间>/：boot.log（这次开机，qinit 和内核的）、boot.prev.log、sdboots（卡上的 boot.scr 跑过几次）。
# 卡在出厂系统里是 mmcblk0（eMMC 是 mmcblk2）。写之前核对卡的大小和分区名，不对就停。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${DEVLOOP_OUT:-$PWD/out/devloop}
CARD=/dev/mmcblk0
BOOTFS=${CARD}p5
STATE=${CARD}p6

command -v adb >/dev/null || { echo "没有 adb：brew install android-platform-tools" >&2; exit 1; }
# 在出厂系统里跑一段 shell。adb exec-out 和这台的 adb shell 都不带回退出码：在后面打一个标记，Mac 这边拆出来当返回值。
# 只用来跑出文本的命令（输出过 $(...)，二进制会坏）。
dev() {
  local o
  o=$(adb exec-out "( $1
); echo QING_RC=\$?") || return 1
  [[ $o == *QING_RC=* ]] || { echo "adb 没跑完：$1" >&2; return 1; }
  printf '%s' "${o%QING_RC=*}"
  return "${o##*QING_RC=}"
}
need_device() {
  [ "$(adb devices | grep -c 'device$')" = 1 ] || { echo "adb 要看到正好一台设备：" >&2; adb devices >&2; exit 1; }
  adb root >/dev/null 2>&1 && adb wait-for-device
  [ "$(dev "tr -d '\\0' < /proc/device-tree/model")" = "spacemit k1-x MUSE-Pi-Pro board" ] ||
    { echo "这不是出厂系统（板名不对）" >&2; exit 1; }
  dev "test -b $CARD" || { echo "出厂系统里看不到卡（$CARD）" >&2; exit 1; }
}
# 把卡上的分区都卸掉：出厂系统会自动挂插进来的卡。
unmount_card() { dev "for m in \$(grep -o '^${CARD}p[0-9]* [^ ]*' /proc/mounts | cut -d' ' -f2); do umount \$m; done; true"; }
is_devcard() { [ "$(dev "cat /sys/class/block/mmcblk0p5/uevent" | sed -n 's/^PARTNAME=//p')" = bootfs ]; }

write() {
  local img=${1:?镜像}
  [ -f "$img" ] || { echo "没有 $img" >&2; exit 1; }
  need_device
  local size; size=$(dev "blockdev --getsize64 $CARD")
  [ "$(stat -f %z "$img" 2>/dev/null || stat -c %s "$img")" -le "$size" ] || { echo "卡太小" >&2; exit 1; }
  echo "== 卡上现在的分区："
  dev "for p in /sys/class/block/mmcblk0p*; do echo \"  \$(basename \$p) \$(sed -n 's/^PARTNAME=//p' \$p/uevent)\"; done"
  if [ "${YES:-}" != 1 ]; then
    read -r -p "整张卡（$((size / 1000000000)) GB）都写掉，原来的东西没了。接着写？[y/N] " a
    [ "$a" = y ] || exit 1
  fi
  unmount_card
  echo "== 写卡（压缩着传）"
  gzip -1 -c "$img" | adb exec-in "sh -c 'gunzip -c | dd of=$CARD bs=4M conv=fsync 2>/dev/null; sync'"
  # 重读分区表：写的时候出厂系统可能又把旧分区挂上了，卸掉再读，读不成多试几次。
  local i
  for i in 1 2 3 4 5; do unmount_card; dev "blockdev --rereadpt $CARD" 2>/dev/null && break; sleep 2; done
  sleep 1; unmount_card
  is_devcard || { echo "写完了，但分区 5 不是 bootfs：看一下卡" >&2; exit 1; }
  echo "写好了。下一步：devloop.sh run"
}

# 在出厂系统里挂上卡的启动分区，跑一段 shell，卸掉。
with_bootfs() { dev "m=\$(mktemp -d); mount -t vfat $BOOTFS \$m && cd \$m && ( $1 ); r=\$?; cd /; sync; umount \$m; rmdir \$m; exit \$r"; }

EMMC_ENV=/boot/env_k1-x.txt
hook() {
  need_device
  dev "grep -q ' /boot ' /proc/mounts && test -f $EMMC_ENV" || { echo "出厂系统里没有 $EMMC_ENV" >&2; exit 1; }
  if dev "grep -q '^qing_hook=' $EMMC_ENV"; then echo "已经有钩子了"; dev "cat $EMMC_ENV"; return; fi
  mkdir -p "$OUT"
  dev "cat $EMMC_ENV" > "$OUT/env_k1-x.txt.factory"
  [ -s "$OUT/env_k1-x.txt.factory" ] || { echo "读不到 $EMMC_ENV" >&2; exit 1; }
  dev "test -f $EMMC_ENV.qing-orig || cp $EMMC_ENV $EMMC_ENV.qing-orig"
  # 原文件末尾要是没有换行，钩子会接在最后一行上。
  { cat "$OUT/env_k1-x.txt.factory"; [ -z "$(tail -c1 "$OUT/env_k1-x.txt.factory")" ] || echo; cat "$HERE/emmc-hook.txt"; } > "$OUT/env_k1-x.txt.hook"
  adb push "$OUT/env_k1-x.txt.hook" /tmp/devloop-env >/dev/null
  dev "cp /tmp/devloop-env $EMMC_ENV.new && chmod 644 $EMMC_ENV.new && sync && mv $EMMC_ENV.new $EMMC_ENV && sync && rm /tmp/devloop-env"
  cmp -s <(dev "cat $EMMC_ENV") "$OUT/env_k1-x.txt.hook" || { echo "写进去的和要写的不一样：devloop.sh unhook" >&2; exit 1; }
  echo "加好了（原文件在 $EMMC_ENV.qing-orig 和 $OUT/env_k1-x.txt.factory）："; dev "cat $EMMC_ENV"
}
unhook() {
  need_device
  dev "test -f $EMMC_ENV.qing-orig" || { echo "没有备份 $EMMC_ENV.qing-orig" >&2; exit 1; }
  dev "cp $EMMC_ENV.qing-orig $EMMC_ENV.new && sync && mv $EMMC_ENV.new $EMMC_ENV && sync"
  echo "换回了原文件："; dev "cat $EMMC_ENV"
}

push() {
  local dir=${1:?目录}
  need_device; is_devcard || { echo "卡还不是开发卡：先 devloop.sh write" >&2; exit 1; }
  unmount_card
  local f any=0
  for f in Image initramfs.cpio.gz k1-musepi-pro.dtb; do
    [ -f "$dir/$f" ] || continue
    adb push "$dir/$f" "/tmp/devloop-$f" >/dev/null
    with_bootfs "cp /tmp/devloop-$f a/$f && rm /tmp/devloop-$f"
    echo "  换了 a/$f"; any=1
  done
  [ $any = 1 ] || { echo "$dir 里没有 Image、initramfs.cpio.gz、k1-musepi-pro.dtb" >&2; exit 1; }
}

log() {
  local d; d=$OUT/$(date +%Y%m%d-%H%M%S); mkdir -p "$d"
  unmount_card
  with_bootfs "od -An -tu4 sdboots; od -An -c -N1 once" > "$d/sdboots" 2>&1 || true
  dev "m=\$(mktemp -d); mount -o ro $STATE \$m && { cat \$m/log/boot.log > /tmp/devloop-boot.log; cat \$m/log/boot.prev.log > /tmp/devloop-boot.prev.log; }; umount \$m; rmdir \$m" 2>/dev/null || true
  adb pull /tmp/devloop-boot.log "$d/boot.log" >/dev/null 2>&1 || echo "状态盘上没有 boot.log：主线没起到 qinit 存日志那一步" | tee "$d/boot.log"
  adb pull /tmp/devloop-boot.prev.log "$d/boot.prev.log" >/dev/null 2>&1 || true
  echo "日志在 $d"
  echo "  卡上的 boot.scr 跑过的次数、once：$(tr -s ' \n' ' ' < "$d/sdboots")"
  grep -E '^\[init\]' "$d/boot.log" | tail -5 || true
}

run() {
  local secs=${1:-90}
  need_device; is_devcard || { echo "卡还不是开发卡：先 devloop.sh write" >&2; exit 1; }
  unmount_card
  with_bootfs "printf 1 > once; printf 'qing_extra=qing.reboot_after=$secs qing.dev=1\n' > devargs.txt"
  echo "== 重启进主线，跑 $secs 秒回来（卡死了就断电重开）"
  adb reboot
  # 先等它掉线，再等它回来：开主线、跑完、再开出厂系统，大概要 secs + 两分钟。
  local t=0
  while adb devices | grep -q 'device$'; do sleep 1; t=$((t + 1)); [ $t -lt 60 ] || break; done
  t=0
  until adb devices | grep -q 'device$'; do
    sleep 2; t=$((t + 2))
    [ $t -lt $((secs + 300)) ] && continue
    echo "等了 $((secs + 300)) 秒还没回到出厂系统：多半卡在主线里。断电重开，再 devloop.sh log" >&2; exit 1
  done
  adb root >/dev/null 2>&1 && adb wait-for-device
  sleep 5
  log
}

case "${1:-}" in
  hook) hook ;;
  unhook) unhook ;;
  write) shift; write "$@" ;;
  push) shift; push "$@" ;;
  run) shift; run "$@" ;;
  log) need_device; log ;;
  *) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
