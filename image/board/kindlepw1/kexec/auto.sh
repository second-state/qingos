#!/bin/sh
# 板子 kindlepw1：出厂系统开机后自己跳进 QingOS。在出厂系统里跑（busybox 的 sh）。
# 装法：拷成用户盘的 usbnet/bin/emergency.sh。USBNetwork 的开机任务（/etc/upstart/usbnet.conf）
# 在 volumd 起来以后先看这个文件，有就只跑它。所以不用写出厂的分区。删掉这个文件就不再自己跳。
# 选槽和「什么时候不跳」都在 boot.sh 里（QING_AUTO=1）。跳成了这个脚本不会往下走。
# 没跳（有 STAY、两个槽都连着起不来、文件不全）：把 USBNetwork 照原样起起来，人还能从电脑上连进出厂系统。
D=/mnt/us/vp
U=/mnt/us/usbnet
{
  echo "== $(date) 开机 $(cut -d' ' -f1 /proc/uptime) 秒"
  # 旧的 boot.sh 不认 QING_AUTO，次数用完会重置再起，设备会一直重启。不认就不跳。
  if grep -q QING_AUTO "$D/boot.sh" 2>/dev/null; then
    QING_AUTO=1 sh "$D/boot.sh" "$D"
    echo "没跳，boot.sh 退出码 $?"
  else
    echo "没有 $D/boot.sh，或者它是不认 QING_AUTO 的旧版"
  fi
} > "$D/auto.log" 2>&1
sync
# 下面照 usbnet.conf 里没有 emergency.sh 时做的两件事。
[ -f "$U/bin/usbnet-link" ] && sh "$U/bin/usbnet-link" unlink
[ -f "$U/auto" ] && [ -f "$U/bin/usbnetwork" ] && sh "$U/bin/usbnetwork"
exit 0
