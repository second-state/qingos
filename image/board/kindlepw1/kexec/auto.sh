#!/bin/sh
# 板子 kindlepw1：出厂系统开机后自己跳进 QingOS。在出厂系统里跑（busybox 的 sh）。
# 装法：拷成用户盘的 usbnet/bin/emergency.sh。USBNetwork 的开机任务（/etc/upstart/usbnet.conf）
# 在 volumd 起来以后先看这个文件，有就只跑它。所以不用写出厂的分区。删掉这个文件就不再自己跳。
# 选槽和「什么时候不跳」都在 boot.sh 里（QING_AUTO=1）。跳成了这个脚本不会往下走。
# 没跳（有 STAY、两个槽都连着起不来、文件不全）：把 USBNetwork 照原样起起来，人还能从电脑上连进出厂系统。
#
# 记录先写在内存里（/tmp），再接到用户盘的 vp/auto.log 后面。跳不跳不能取决于用户盘上的记录写不写得了：
# 第一版把跳写在「输出到 vp/auto.log」的那一段里，文件打不开时整段不跑。
D=/mnt/us/vp
U=/mnt/us/usbnet
T=/tmp/qing-auto.log
note() { echo "$*" >> $T; }
keep() { [ -d "$D" ] && { tail -n 60 "$D/auto.log" 2>/dev/null; cat $T; } > "$D/auto.log.new" 2>/dev/null && mv "$D/auto.log.new" "$D/auto.log" 2>/dev/null; sync; }
: > $T
note "== $(date) 开机 $(cut -d' ' -f1 /proc/uptime) 秒，用户盘：$(grep -c ' /mnt/us ' /proc/mounts) 处挂着，$(touch "$D/.w" 2>/dev/null && rm -f "$D/.w" && echo 可写 || echo 不可写)"
# 旧的 boot.sh 不认 QING_AUTO，次数用完会重置再起，设备会一直重启。不认就不跳。
if grep -q QING_AUTO "$D/boot.sh" 2>/dev/null; then
  note "跑 boot.sh"
  keep
  QING_AUTO=1 sh "$D/boot.sh" "$D" >> $T 2>&1
  note "没跳，boot.sh 退出码 $?"
else
  note "没有 $D/boot.sh，或者它是不认 QING_AUTO 的旧版"
fi
# 下面照 usbnet.conf 里没有 emergency.sh 时做的两件事。
[ -f "$U/bin/usbnet-link" ] && sh "$U/bin/usbnet-link" unlink >> $T 2>&1
# 出厂系统每次开机会把这个任务起两遍（真机上是开机后 12 秒和 34 秒）。usbnetwork 是来回切的：
# 已经切到网络了再跑一遍，会切回 U 盘。所以只在还没切过去时跑。
if [ -f "$U/auto" ] && [ -f "$U/bin/usbnetwork" ] && ! lsmod | grep -q g_ether; then
  sh "$U/bin/usbnetwork" >> $T 2>&1
  note "usbnetwork 退出码 $?，g_ether：$(lsmod | grep -c g_ether)"
fi
keep
exit 0
