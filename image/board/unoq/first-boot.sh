#!/usr/bin/env bash
# 板子到了第一天，在**开发机**上跑这个：它通过 adb 进出厂系统，把该看的看一遍、该装的装上、该建的建好。
# 每一步先打印、再做；会改板子的步骤要你敲回车。中途退出不留半截。
#
#   image/board/unoq/first-boot.sh [--default]     # 装好启动项（默认不设成默认，稳了再 --default）
#
# 要先有包：CI 的 qing-unoq.zip 解到 image/out/unoq/，或者 ARCH=arm64 image/build.sh。

set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
PKG=${PKG:-$HERE/../../out/unoq}
NOTES=$HERE/../../out/unoq-board-notes.txt

need() { command -v "$1" >/dev/null || { echo "要 $1" >&2; exit 1; }; }
need adb
ask() { read -r -p "$1 [回车继续 / Ctrl-C 退出] " _; }
# 出厂系统的 sudo 要密码：带 -t 给它一个终端，密码在你的终端里敲。

echo "== 0. 包齐不齐"
for f in Image initramfs.cpio.gz qrb2210-arduino-imola.dtb; do
  [ -f "$PKG/$f" ] || { echo "缺 $PKG/${f}（先拿 CI 的 qing-unoq.zip 解到那，或者 ARCH=arm64 image/build.sh）" >&2; exit 1; }
done
ls -lh "$PKG"/Image "$PKG"/initramfs.cpio.gz "$PKG"/*.dtb | awk '{print "   " $5 "\t" $9}'

echo "== 1. 板子在不在（USB-C 上的 adb）"
adb wait-for-device
adb shell true || { echo "adb 连不上。接 USB-C，出厂系统起来之后再试" >&2; exit 1; }

echo "== 2. 出厂的样子，记到 ${NOTES}（README 里要对的几样）"
mkdir -p "$(dirname "$NOTES")"
{
  echo "# $(date)"
  echo "## /proc/cmdline"; adb shell cat /proc/cmdline
  echo "## 启动项"; adb shell 'ls /boot/efi/loader/entries/ 2>/dev/null; cat /boot/efi/loader/entries/*.conf 2>/dev/null; cat /boot/efi/loader/loader.conf 2>/dev/null'
  echo "## 设备树"; adb shell 'ls /boot/efi/dtb/qcom/ 2>/dev/null | grep -i imola'
  echo "## 串口（MCU 那条线叫什么）"; adb shell 'ls -l /dev/ttyMSM* /dev/ttyHS* 2>/dev/null'
  echo "## 分区"; adb shell 'lsblk -o NAME,SIZE,FSTYPE,LABEL,MOUNTPOINT'
  echo "## 输入设备（触摸）"; adb shell 'ls -l /dev/input/ 2>/dev/null; cat /proc/bus/input/devices 2>/dev/null | grep -E "^N:|^H:"'
  echo "## 显示（屏是微雪 8-DSI-TOUCH-A：看出厂内核怎么认它）"; adb shell 'ls /dev/dri/ 2>/dev/null; ls /sys/class/backlight/ 2>/dev/null; ls /sys/bus/i2c/devices/ 2>/dev/null; dmesg 2>/dev/null | grep -iE "dsi|panel|goodix|gt9|jd9365|backlight|msm" | head -40; ls /boot/efi/dtb/qcom/overlays/ 2>/dev/null; cat /sys/firmware/devicetree/base/model 2>/dev/null; echo'
  echo "## USB"; adb shell 'lsusb 2>/dev/null || ls /sys/bus/usb/devices/'
  echo "## 内核"; adb shell uname -a
  echo "## 固件（Wi‑Fi、modem、GPU 要的；出厂系统里有就拷）"; adb shell 'ls -la /lib/firmware/qcom/qcm2290/ /lib/firmware/ath10k/WCN3990/hw1.0/ 2>/dev/null; ls /lib/firmware/ath10k/WCN3990/hw1.0/qcm2290 2>/dev/null; ls /lib/firmware/updates 2>/dev/null'
} | tee -a "$NOTES"
echo
echo "   对一下："
echo "   - cmdline 里有没有 clk_ignore_unused pd_ignore_unused（有的话我们的启动项照抄就对）"
echo "   - 串口：MCU 那条线出厂叫 ttyHS1（2026-10-20 对过）→ 不一样就改 qing.toml 的 [bridge] serial"
echo "   - 分区：哪个是 /home/arduino（69）→ 第 4 步要拿它当状态分区"
echo "   - 显示：dmesg 里面板和触摸叫什么、/dev/dri 有没有 → 擎的内核配置和设备树照它写（board/unoq/hardware.md）"
ask "看完了？"

echo "== 3. 装启动项（不动出厂系统，菜单里多一个「擎 qing」）"
adb shell mkdir -p /tmp/qing
adb push "$PKG/Image" "$PKG/initramfs.cpio.gz" "$PKG/qrb2210-arduino-imola.dtb" /tmp/qing/ >/dev/null
for f in qrb2210-arduino-imola-host.dtb qrb2210-arduino-imola-screen.dtb; do
  [ -f "$PKG/$f" ] && adb push "$PKG/$f" /tmp/qing/ >/dev/null
done
adb push "$HERE/install.sh" /tmp/qing/ >/dev/null
adb shell -t "sudo bash /tmp/qing/install.sh ${1:-}"

echo "== 4. 状态分区（授权、设置、key、app 数据、模型）"
echo "   方案 A（省事）：把 /home/arduino 那个分区（通常是 mmcblk0p69）格成 ext4、卷标 qing-state。它上面的东西会没。"
echo "   方案 B：先跳过。没有状态分区也能起，只是存储在内存里、没字体。"
read -r -p "   要做方案 A 吗？输入分区名（比如 mmcblk0p69）或者直接回车跳过： " PART
if [ -n "$PART" ]; then
  adb shell "lsblk -o NAME,SIZE,FSTYPE,LABEL,MOUNTPOINT /dev/$PART"
  ask "就是它？上面的数据会清掉。"
  adb shell -t "sudo umount /dev/$PART 2>/dev/null || true"
  adb shell -t "sudo mkfs.ext4 -q -F -L qing-state /dev/$PART"
  if [ -f "$PKG/qing-data.squashfs" ]; then
    echo "   放字体（qing-data.squashfs）"
    adb push "$PKG/qing-data.squashfs" /tmp/qing/ >/dev/null
    adb shell -t "sudo mount /dev/$PART /mnt && sudo cp /tmp/qing/qing-data.squashfs /mnt/ && sudo umount /mnt"
  fi
  echo "   把出厂系统的固件拷到状态盘（/var/qing/firmware：Wi‑Fi 的 ath10k、modem、adsp、GPU）。启动项 firmware_class.path 指着它。"
  adb shell -t "sudo mount /dev/$PART /mnt && sudo mkdir -p /mnt/firmware && sudo cp -r /lib/firmware/qcom /lib/firmware/ath10k /mnt/firmware/ 2>/dev/null; ls /mnt/firmware; sudo umount /mnt"
  echo "   状态分区好了：/dev/${PART}（卷标 qing-state）"
fi

echo "== 5. 重启，串口菜单里选「擎 qing」"
echo "   串口在 JCTL 4/6 脚，1.8 V，115200；没串口就等一分钟开手机 http://qing.local/（口令 1234）。"
echo "   起不来：按 README「第一次开机要看的」那张表一样一样对；救砖：JCTL 1/2 短接进 EDL。"
ask "重启？"
adb shell -t sudo reboot || true
echo "   重启了。"
