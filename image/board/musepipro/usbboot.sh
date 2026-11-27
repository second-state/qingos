#!/usr/bin/env bash
# 经烧录孔开一次主线，不写 eMMC、不写卡（码客龙 Long Mini，2026-11-23）。
# 烧录模式下 BROM 从 USB 收 FSBL，FSBL 收厂商 U-Boot；U-Boot 的 fastboot 把收到的东西放在 0x08000000，
# boot 命令执行环境变量 fastboot_bootcmd，这个变量能用 oem env set 写（厂商源码 drivers/fastboot/）。
# 所以送一段 U-Boot 脚本（usbboot.cmd）加主线的内核、initramfs、设备树，让脚本去 booti。
#
#   usbboot.sh [秒]      开一次主线，跑这么多秒（默认 90）qinit 存日志、重启，回到 eMMC 的出厂系统，再取卡上的日志
#
# 出厂系统开着、adb 连得上时全自动：adb reboot bootloader 让 eMMC 上的 U-Boot 进 fastboot。
# adb 连不上时等烧录模式（断电，按住烧录孔上电，3 到 5 秒后松开）。主线的东西在 image/out/musepipro/。
# 不要插卡：卡插着冷启动，BROM 会停在 USB 下载模式（11-23 见过）。
# FSBL 和 U-Boot 用出厂的（image/out/factory-boot/ 里的分区备份，剪到真实长度：BROM 不收超过 0x36000 的 FSBL）。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
IMG=$(cd "$HERE/../.." && pwd)/out
SRC=${USBBOOT_SRC:-$IMG/musepipro}
FACTORY=$IMG/factory-boot
W=$IMG/usbboot; mkdir -p "$W"
SECS=${1:-90}
FB() { python3 -I "$HERE/k1fastboot.py" "$@"; }

for f in Image initramfs.cpio.gz k1-musepi-pro.dtb; do [ -f "$SRC/$f" ] || { echo "没有 $SRC/$f" >&2; exit 1; }; done
for f in p1.bin p4.bin; do [ -f "$FACTORY/$f" ] || { echo "没有出厂的 $FACTORY/$f" >&2; exit 1; }; done
head -c $((0x2ee00)) "$FACTORY/p1.bin" > "$W/fsbl.bin"
head -c $((0x1e4600)) "$FACTORY/p4.bin" > "$W/u-boot.itb"

# USBBOOT_SRC、USBBOOT_ARGS：换一套内核和启动参数（验这条路本身时送出厂的内核）。主线的参数和 boot.cmd 一样，再加 qinit 跑满几秒重启。
ARGS=${USBBOOT_ARGS:-console=ttyGS0,115200 console=ttyS0,115200 earlycon=sbi clk_ignore_unused pd_ignore_unused init=/init panic=5 qing.slot=a qing.reboot_after=$SECS qing.dev=1}
# 送过去的一块：头 1 MiB 空着，1 MiB 处是 U-Boot 脚本（usbboot.cmd），2 MiB 起依次是内核、initramfs、设备树，各自对齐到 1 MiB。
sz() { stat -f %z "$1"; }
pad() { head -c $(( (0x100000 - $(sz "$1") % 0x100000) % 0x100000 )) /dev/zero; }
up() { echo $(( ($1 + 0xfffff) / 0x100000 * 0x100000 )); }
KA=$((0x08200000)); RA=$((KA + $(up $(sz "$SRC/Image")))); DA=$((RA + $(up $(sz "$SRC/initramfs.cpio.gz"))))
sed -e "s|@KADDR@|$(printf 0x%x $KA)|; s|@KSIZE@|$(printf 0x%x $(sz "$SRC/Image"))|" \
    -e "s|@RADDR@|$(printf 0x%x $RA)|; s|@RSIZE@|$(printf 0x%x $(sz "$SRC/initramfs.cpio.gz"))|g" \
    -e "s|@DADDR@|$(printf 0x%x $DA)|; s|@DSIZE@|$(printf 0x%x $(sz "$SRC/k1-musepi-pro.dtb"))|" \
    -e "s|@ARGS@|$ARGS|; s|@WDT@|$(( (SECS + 90) * 1000 ))|" "$HERE/usbboot.cmd" | grep -v '^#' > "$W/usbboot.cmd"
python3 -I "$HERE/../rg34xxsp/mkscr.py" "$W/usbboot.cmd" "$W/usbboot.scr" riscv
{ head -c $((0x100000)) /dev/zero; cat "$W/usbboot.scr"; pad "$W/usbboot.scr"
  cat "$SRC/Image"; pad "$SRC/Image"; cat "$SRC/initramfs.cpio.gz"; pad "$SRC/initramfs.cpio.gz"; cat "$SRC/k1-musepi-pro.dtb"; } > "$W/qing-usb.bin"
[ "$(sz "$W/qing-usb.bin")" -lt $((0x10000000)) ] || { echo "超过 fastboot 的缓冲（256 MiB）" >&2; exit 1; }

# 只有 U-Boot 认得 eMMC 的分区：BROM、FSBL 都回 not implemented。
in_uboot() { FB getvar:partition-type:bootfs >/dev/null 2>&1; }
if adb devices | grep -q 'device$'; then
  # 出厂系统开着：让 eMMC 上的 U-Boot 进 fastboot，不用按烧录孔。这时 continue 以后跑的是 bootcmd。
  echo "== 出厂系统重启进 U-Boot 的 fastboot"
  adb reboot bootloader
  t=0; until in_uboot; do sleep 1; t=$((t + 1)); [ $t -lt 60 ] || { echo "U-Boot 的 fastboot 没出来" >&2; exit 1; }; done
  GO=(continue)
else
  # 烧录模式（断电，按住烧录孔上电）：BROM 收 FSBL，FSBL 收 U-Boot。这时 U-Boot 会把 bootcmd 改掉，用 boot 命令跑 fastboot_bootcmd。
  echo "== 等烧录模式（USB 361c:1001）"
  until FB getvar:version >/dev/null 2>&1; do sleep 1; done
  if ! in_uboot; then
    echo "== 送 FSBL"; FB stage:"$W/fsbl.bin" continue; sleep 4
    echo "== 送 U-Boot"; FB getvar:product stage:"$W/u-boot.itb" continue; sleep 6
    in_uboot || { echo "U-Boot 没起来" >&2; exit 1; }
  fi
  GO=(boot)
fi
echo "== 送主线（$(du -h "$W/qing-usb.bin" | cut -f1)），开机"
FB stage:"$W/qing-usb.bin" "oem env:set bootcmd:source 0x08100000" "oem env:set fastboot_bootcmd:source 0x08100000" "oem env:set qing_usb:1" "${GO[@]}"

echo "== 主线跑 $SECS 秒，再开回出厂系统（卡死了就断电重开，再 devloop.sh log）"
# 计时到 0.1 秒：调试内核用回来的时间传数（debug/panic-debug.patch）。
now() { perl -MTime::HiRes=time -e 'printf "%.1f", time'; }
t0=$(now); t=0; k=0
until adb devices | grep -q 'device$'; do
  sleep 0.5; k=$((k + 1)); t=$(perl -e "printf '%d', $(now) - $t0")
  # 重启以后 BROM 没从 eMMC 开、退到了 USB 下载（11-23 见过：卡插着冷启动就这样）：主线其实已经重启了。
  if [ $t -gt 20 ] && [ $((k % 10)) = 0 ] && FB getvar:version >/dev/null 2>&1; then
    echo "过了 $t 秒，板子重启后停在 BROM 的 USB 下载模式：主线自己重启了，但 BROM 没开 eMMC。拔卡断电重开" >&2; exit 2
  fi
  [ $t -lt $((SECS + 300)) ] || { echo "等了 $((SECS + 300)) 秒还没回到出厂系统：多半卡在主线里。断电重开，再 devloop.sh log" >&2; exit 1; }
done
echo "过了 $(perl -e "printf '%.1f', $(now) - $t0") 秒回到出厂系统"
adb exec-out 'test -b /dev/mmcblk0 && echo card' | grep -q card || { echo "没插卡，没有日志可取"; exit 0; }
sleep 5
DEVLOOP_OUT=${DEVLOOP_OUT:-$IMG/devloop} "$HERE/devloop.sh" log
