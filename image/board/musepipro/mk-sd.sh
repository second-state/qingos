#!/usr/bin/env bash
# 把板子 musepipro 的产物拼成一张 SD 卡的镜像。build.sh 和 image/build.sh 跑完以后跑（docker 的 build.sh 会调它）。
#
#   image/board/musepipro/mk-sd.sh <输出目录>
#
# 卡上的样子（GPT。厂商 SPL 按分区名找 opensbi 和 uboot，U-Boot 按分区名找 bootfs）：
#   0          bootinfo_sd.bin（80 字节，在保护 MBR 的引导代码区里）：BROM 从这里读 FSBL 在哪
#   128 KiB    分区 fsbl，FSBL.bin（bootinfo 里写的 spl0_offset）
#   384 KiB    分区 env，厂商 U-Boot 存环境的地方（CONFIG_ENV_OFFSET）。空着，U-Boot 用编进去的默认环境
#   1 MiB      分区 opensbi，fw_dynamic.itb
#   2 MiB      分区 uboot，u-boot.itb（厂商的有 1.9 MiB，分区给 6 MiB）
#   8 MiB      分区 bootfs，FAT32，卷标 QING：env_k1-x.txt（把 bootcmd 换成读 boot.scr）、boot.scr（选槽）、a/ 和 b/ 两个槽。
#              槽里是 Image、initramfs.cpio.gz、k1-musepi-pro.dtb、qing-data.squashfs（数据盘跟着槽走）。
#              出厂只写 a，b 空着，第一次在线升级写 b。uboot.env 由 boot.scr 第一次开机时写出来。
#   紧接着     分区 state，ext4，卷标 qing-state：状态盘。是最后一个分区：厂商 U-Boot 从 SD 开机时把它的分区项扩到卡尾
# 不放 partition_universal.json：U-Boot 在卡的 bootfs 上见到它，会照它刷 eMMC（厂商的卡刷）。
# 产物 <输出目录>/qing-musepipro.img。写卡见 README.md。
set -euo pipefail
OUT=$(realpath -m "${1:?输出目录}")
HERE=$(cd "$(dirname "$0")" && pwd)
for f in Image initramfs.cpio.gz k1-musepi-pro.dtb bootinfo_sd.bin FSBL.bin fw_dynamic.itb u-boot.itb; do
  [ -f "$OUT/$f" ] || { echo "没有 $OUT/$f：先跑 BOARD=musepipro ARCH=riscv64 image/docker/build.sh" >&2; exit 1; }
done
# 每样放进它的分区里要放得下。FSBL 还不能超过 bootinfo 里写的 spl_size_limit（0x36000）。
fits() { [ "$(stat -c %s "$OUT/$1")" -le "$2" ] || { echo "$1 太大：$(stat -c %s "$OUT/$1") 字节，最多 $2" >&2; exit 1; }; }
fits FSBL.bin $((0x36000)); fits fw_dynamic.itb $((2048 * 512)); fits u-boot.itb $((12288 * 512))
BOOT_MB=${BOOT_MB:-256}
STATE_MB=${STATE_MB:-1024}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

# 分区 bootfs：FAT32。
# DEVLOOP=1：开发卡（devloop.sh）。boot.scr 换成 devloop.cmd，选槽的 boot.cmd 编成 qing.scr 由它调。
if [ "${DEVLOOP:-0}" = 1 ]; then
  python3 -I "$HERE/../rg34xxsp/mkscr.py" "$HERE/devloop.cmd" "$W/boot.scr" riscv
  python3 -I "$HERE/../rg34xxsp/mkscr.py" "$HERE/boot.cmd" "$W/qing.scr" riscv
else
  python3 -I "$HERE/../rg34xxsp/mkscr.py" "$HERE/boot.cmd" "$W/boot.scr" riscv
fi
truncate -s "${BOOT_MB}M" "$W/boot.img"
mkfs.vfat -F 32 -n QING "$W/boot.img" >/dev/null
mcopy -i "$W/boot.img" "$W/boot.scr" "$HERE/env_k1-x.txt" ::/
[ -f "$W/qing.scr" ] && mcopy -i "$W/boot.img" "$W/qing.scr" ::/
mmd -i "$W/boot.img" ::/a ::/b
mcopy -i "$W/boot.img" "$OUT/Image" "$OUT/initramfs.cpio.gz" "$OUT/k1-musepi-pro.dtb" ::/a/
# 真设备用的那份数据盘（有屏才有字体），qinit 认的名字是 qing-data.squashfs。
[ -f "$OUT/qing-data-device.squashfs" ] && mcopy -i "$W/boot.img" "$OUT/qing-data-device.squashfs" ::/a/qing-data.squashfs

# 分区 state：状态盘。qinit 按卷标 qing-state 找它。
mkdir -p "$W/state"
truncate -s "${STATE_MB}M" "$W/state.img"
mkfs.ext4 -q -F -L qing-state -d "$W/state" "$W/state.img"

# 分区表：起点和大小都按扇区（512 字节）。-a 1：fsbl、env 不在 1 MiB 边界上。
S_FSBL=256; N_FSBL=512
S_ENV=768; N_ENV=128
S_SBI=2048; N_SBI=2048
S_UB=4096; N_UB=12288
S_BOOT=16384; N_BOOT=$((BOOT_MB * 2048))
S_STATE=$((S_BOOT + N_BOOT)); N_STATE=$((STATE_MB * 2048))
IMG=$OUT/qing-musepipro.img
rm -f "$IMG"; truncate -s $(((S_STATE + N_STATE + 2048) * 512)) "$IMG"
sgdisk -a 1 -U R \
  -n 1:$S_FSBL:+$N_FSBL   -c 1:fsbl    -t 1:8300 \
  -n 2:$S_ENV:+$N_ENV     -c 2:env     -t 2:8300 \
  -n 3:$S_SBI:+$N_SBI     -c 3:opensbi -t 3:8300 \
  -n 4:$S_UB:+$N_UB       -c 4:uboot   -t 4:8300 \
  -n 5:$S_BOOT:+$N_BOOT   -c 5:bootfs  -t 5:0700 -A 5:set:2 \
  -n 6:$S_STATE:+$N_STATE -c 6:state   -t 6:8300 \
  "$IMG" >/dev/null
put() { dd if="$1" of="$IMG" bs=512 seek="$2" conv=notrunc status=none; }
# 开发卡不写 bootinfo：BROM 就不从卡开（从卡开会卡住，11-23 没查出原因），照常开 eMMC，由 eMMC 上的钩子读卡（devloop.sh hook）。
[ "${DEVLOOP:-0}" = 1 ] || put "$OUT/bootinfo_sd.bin" 0
put "$OUT/FSBL.bin" $S_FSBL
put "$OUT/fw_dynamic.itb" $S_SBI
put "$OUT/u-boot.itb" $S_UB
put "$W/boot.img" $S_BOOT
put "$W/state.img" $S_STATE
# 保护 MBR 的分区项在 446 处，bootinfo 只有 80 字节：两样不重叠。查一遍分区表还在。
sgdisk -v "$IMG" >/dev/null || { echo "分区表坏了" >&2; exit 1; }
echo "   SD 卡镜像 $IMG（$(du -h "$IMG" | cut -f1)）"
