#!/usr/bin/env bash
# 把板子 rg34xxsp 的产物拼成一张 SD 卡的镜像。build.sh 和 image/build.sh 跑完以后跑（docker 的 build.sh 会调它）。
#
#   image/board/rg34xxsp/mk-sd.sh <输出目录>
#   PANEL=v1 DDR=lpddr3 image/board/rg34xxsp/mk-sd.sh <输出目录>   # 指定屏和内存（两样都要写）
# 默认一张卡两种机器都能用：开机固件自己认内存，boot.scr 照内存选设备树（LPDDR4 配屏 v1，LPDDR3 配屏 v2）。
# 四份设备树都在槽里。别的组合用上面第二种写法，或者改卡上 uboot.env 的 FDT_FILE。
#
# 卡上的样子（照 ROCKNIX，见 docs/research/rg34xxsp-bringup-2026-11-10.md 第 5.4 节）：
#   0          MBR
#   8 KiB      SPL A（BROM 先读这份）       开机固件 firmware.bin 切成 SPL 和 FIT，各写两份：
#   256 KiB    SPL B（A 坏了 BROM 读这份）   在线换固件时断电也有一份能起（crates/qconsole/src/bootfw.rs）
#   1 MiB      FIT A（BL31 + U-Boot）
#   2 MiB      FIT B
#   16 MiB 起  分区 1，FAT32，卷标 QING：boot.scr（选槽，ADR 0053 第 7 条），a/ 和 b/ 两个槽。
#              槽里是 Image、initramfs.cpio.gz、四份 dtb、qing-data.squashfs（数据盘跟着槽走）。
#              出厂只写 a，b 空着，第一次在线升级写 b。uboot.env 由 boot.scr 第一次开机时 saveenv 写出来。
#   紧接着     分区 2，ext4，卷标 qing-state：状态盘
# 产物 <输出目录>/qing-rg34xxsp.img。写卡：dd if=qing-rg34xxsp.img of=/dev/rdiskN bs=4m（先 diskutil list 看清是哪块）。
set -euo pipefail
OUT=$(realpath -m "${1:?输出目录}")
PANEL=${PANEL:-}
DDR=${DDR:-}
DTB=
if [ -n "$PANEL$DDR" ]; then
  case "$PANEL" in v1) DTB=qing-rg34xx-sp ;; v2) DTB=qing-rg34xx-sp-v2 ;; *) echo "PANEL 只能是 v1 或 v2（和 DDR 一起写）" >&2; exit 1 ;; esac
  case "$DDR" in lpddr4) DTB=$DTB.dtb ;; lpddr3) DTB=$DTB-lpddr3.dtb ;; *) echo "DDR 只能是 lpddr4 或 lpddr3（和 PANEL 一起写）" >&2; exit 1 ;; esac
fi
DTBS="qing-rg34xx-sp.dtb qing-rg34xx-sp-lpddr3.dtb qing-rg34xx-sp-v2.dtb qing-rg34xx-sp-v2-lpddr3.dtb"
for f in Image initramfs.cpio.gz $DTBS firmware.bin; do
  [ -f "$OUT/$f" ] || { echo "没有 $OUT/$f：先在 VibePlay 的仓库里跑 BOARD=rg34xxsp product/build.sh" >&2; exit 1; }
done
BOOT_MB=${BOOT_MB:-256}
STATE_MB=${STATE_MB:-1024}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

# 分区 1：FAT32。U-Boot 的 distro boot 没找到 extlinux/extlinux.conf 就跑 boot.scr，它选槽（boot.cmd）。
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -n "$DTB" ]; then sed "s/@FDT_FILE@/$DTB/" "$HERE/boot.cmd" > "$W/boot.cmd"; else sed '/@FDT_FILE@/d' "$HERE/boot.cmd" > "$W/boot.cmd"; fi
python3 -I "$HERE/mkscr.py" "$W/boot.cmd" "$W/boot.scr"
truncate -s "${BOOT_MB}M" "$W/boot.img"
mkfs.vfat -F 32 -n QING "$W/boot.img" >/dev/null
mcopy -i "$W/boot.img" "$W/boot.scr" ::/boot.scr
mmd -i "$W/boot.img" ::/a ::/b
mcopy -i "$W/boot.img" "$OUT/Image" "$OUT/initramfs.cpio.gz" $(for d in $DTBS; do echo "$OUT/$d"; done) ::/a/
# 真设备用的那份数据盘（字体，没有测试录音），qinit 认的名字是 qing-data.squashfs。
[ -f "$OUT/qing-data-device.squashfs" ] && mcopy -i "$W/boot.img" "$OUT/qing-data-device.squashfs" ::/a/qing-data.squashfs

# 分区 2：状态盘。qinit 按卷标 qing-state 找它。
mkdir -p "$W/state"
truncate -s "${STATE_MB}M" "$W/state.img"
mkfs.ext4 -q -F -L qing-state -d "$W/state" "$W/state.img"

# 拼起来：MBR 自己写（不靠 sfdisk），两个分区都从整 MiB 开始。
IMG=$OUT/qing-rg34xxsp.img
START1=$((16 * 2048)); SIZE1=$((BOOT_MB * 2048)); START2=$((START1 + SIZE1)); SIZE2=$((STATE_MB * 2048))
rm -f "$IMG"; truncate -s $(((START2 + SIZE2) * 512)) "$IMG"
python3 -I - "$IMG" "$START1" "$SIZE1" "$START2" "$SIZE2" <<'PY'
import struct, sys
img, s1, n1, s2, n2 = sys.argv[1], *map(int, sys.argv[2:])
def entry(boot, kind, start, size):
    # CHS 填 0xFFFFFE（超过 8 GiB 的写法），只认 LBA。
    return struct.pack("<B3sB3sII", 0x80 if boot else 0, b"\xfe\xff\xff", kind, b"\xfe\xff\xff", start, size)
mbr = bytearray(512)
mbr[440:444] = struct.pack("<I", 0x51494E47)   # 磁盘号 "QING"
mbr[446:462] = entry(True, 0x0C, s1, n1)       # FAT32（LBA）
mbr[462:478] = entry(False, 0x83, s2, n2)      # Linux
mbr[510:512] = b"\x55\xaa"
with open(img, "r+b") as f:
    f.write(mbr)
PY
# SPL 多长写在它的头里（0x10，小端）。
FW=$OUT/firmware.bin
SPL_LEN=$(od -An -tu4 -j16 -N4 "$FW" | tr -d ' ')
[ $((SPL_LEN % 512)) = 0 ] && [ "$SPL_LEN" -le $((248 * 1024)) ] || { echo "SPL 的长度不对：$SPL_LEN" >&2; exit 1; }
[ $(($(stat -c %s "$FW") - SPL_LEN)) -le $((1024 * 1024)) ] || { echo "FIT 超过 1 MiB，放不下" >&2; exit 1; }
for at in 16 512; do dd if="$FW" of="$IMG" bs=512 seek=$at count=$((SPL_LEN / 512)) conv=notrunc status=none; done
for at in 2048 4096; do dd if="$FW" of="$IMG" bs=512 skip=$((SPL_LEN / 512)) seek=$at conv=notrunc status=none; done
dd if="$W/boot.img" of="$IMG" bs=1M seek=16 conv=notrunc status=none
dd if="$W/state.img" of="$IMG" bs=512 seek="$START2" conv=notrunc status=none
echo "   SD 卡镜像 $IMG（$(du -h "$IMG" | cut -f1)，${DTB:-两种机器都能用}）"
