#!/usr/bin/env bash
# 在 UNO Q 出厂的 Linux 上跑：把擎的内核和 initramfs 放进 ESP，加一条启动项。
# 不动出厂系统的任何东西——它那条启动项还在，开机菜单里多一个“擎 qing”，选错了重启就回去。
#
#   把 image/out/unoq/ 里的 Image、initramfs.cpio.gz、qrb2210-arduino-imola.dtb 和这个脚本一起拷到板子上，
#   然后：sudo bash install.sh [--default]
#
#   --default   以后开机默认进擎（出厂系统在菜单里还能选）
#   --remove    拆掉：删启动项和文件

set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ESP=${ESP:-/boot/efi}
# 两个槽：a、b。第一次装进 a；以后的升级由擎自己写进另一个槽（控制台「升级」），起不来三次自动退回。
SLOT=${SLOT:-a}
DST=$ESP/qing/$SLOT
ENTRY=$ESP/loader/entries/qing-$SLOT.conf

[ "$(id -u)" = 0 ] || { echo "要 sudo" >&2; exit 1; }
[ -d "$ESP/loader/entries" ] || { echo "$ESP 下没有 loader/entries：这不是 systemd-boot 的 ESP？看 README" >&2; exit 1; }

if [ "${1:-}" = --remove ]; then
  rm -rf "$ESP/qing" "$ESP"/loader/entries/qing-*.conf
  sed -i '/^default qing-/d' "$ESP/loader/loader.conf" 2>/dev/null || true
  echo "拆掉了。"
  exit 0
fi

for f in Image initramfs.cpio.gz qrb2210-arduino-imola.dtb; do
  [ -f "$HERE/$f" ] || { echo "缺 $HERE/$f" >&2; exit 1; }
done

mkdir -p "$DST"
cp "$HERE/Image" "$HERE/initramfs.cpio.gz" "$HERE/qrb2210-arduino-imola.dtb" "$DST/"
# 退路设备树（USB 硬写成主机）和带屏的设备树也放过去，启动项里 devicetree 换一行就能切
for f in qrb2210-arduino-imola-host.dtb qrb2210-arduino-imola-screen.dtb; do
  [ -f "$HERE/$f" ] && cp "$HERE/$f" "$DST/"
done

# clk_ignore_unused pd_ignore_unused：固件占着一些时钟和电源域，内核数不清，别关。
# console=ttyMSM0：JCTL 排针上的调试串口（1.8 V！），115200。
rm -f "$ESP"/loader/entries/qing-$SLOT*.conf
cat > "$ENTRY" <<EOF
title      擎 qing（$SLOT）
linux      /qing/$SLOT/Image
initrd     /qing/$SLOT/initramfs.cpio.gz
devicetree /qing/$SLOT/qrb2210-arduino-imola.dtb
options    console=ttyMSM0,115200 clk_ignore_unused pd_ignore_unused init=/init quiet loglevel=4 panic=10 qing.slot=$SLOT firmware_class.path=/var/qing/firmware mac80211_hwsim.radios=0
EOF

if [ "${1:-}" = --default ]; then
  touch "$ESP/loader/loader.conf"
  sed -i '/^default /d' "$ESP/loader/loader.conf"
  echo "default qing-$SLOT*" >> "$ESP/loader/loader.conf"
  echo "装好了，以后默认进擎。"
else
  echo "装好了。重启，串口上的启动菜单里选“擎 qing（$SLOT）”；稳了再 --default。"
fi
command -v bootctl >/dev/null && bootctl list 2>/dev/null | sed -n '1,40p' || true
