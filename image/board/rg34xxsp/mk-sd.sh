#!/usr/bin/env bash
# 把板子 rg34xxsp 的产物拼成一张 SD 卡的镜像。build.sh 和 image/build.sh 跑完以后跑（docker 的 build.sh 会调它）。
#
#   image/board/rg34xxsp/mk-sd.sh <输出目录>
#   PANEL=v1 DDR=lpddr4 image/board/rg34xxsp/mk-sd.sh <输出目录>   # 屏 v1、内存 LPDDR4 时
# 默认是 2026-11-19 到的那台：屏 v2，内存 LPDDR3。
#
# 卡上的样子（照 ROCKNIX，见 docs/research/rg34xxsp-bringup-2026-11-10.md 第 5.4 节）：
#   0          MBR
#   8 KiB      u-boot-<DDR>.bin（BROM 从这里读 SPL）
#   16 MiB 起  分区 1，FAT32，卷标 QING：Image、initramfs.cpio.gz、这台用的 dtb、extlinux/extlinux.conf
#   紧接着     分区 2，ext4，卷标 qing-state：状态盘，数据盘（qing-data-device.squashfs，改名 qing-data.squashfs）放在里面
# 产物 <输出目录>/qing-rg34xxsp.img。写卡：dd if=qing-rg34xxsp.img of=/dev/rdiskN bs=4m（先 diskutil list 看清是哪块）。
set -euo pipefail
OUT=$(realpath -m "${1:?输出目录}")
PANEL=${PANEL:-v2}
DDR=${DDR:-lpddr3}
case "$PANEL" in v1) DTB=qing-rg34xx-sp ;; v2) DTB=qing-rg34xx-sp-v2 ;; *) echo "PANEL 只能是 v1 或 v2" >&2; exit 1 ;; esac
case "$DDR" in lpddr4) DTB=$DTB.dtb ;; lpddr3) DTB=$DTB-lpddr3.dtb ;; *) echo "DDR 只能是 lpddr4 或 lpddr3" >&2; exit 1 ;; esac
for f in Image initramfs.cpio.gz "$DTB" "u-boot-$DDR.bin"; do
  [ -f "$OUT/$f" ] || { echo "没有 $OUT/$f：先在 VibePlay 的仓库里跑 BOARD=rg34xxsp product/build.sh" >&2; exit 1; }
done
BOOT_MB=${BOOT_MB:-256}
STATE_MB=${STATE_MB:-1024}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

# 分区 1：FAT32。U-Boot 的 distro boot 找 extlinux/extlinux.conf。
cat > "$W/extlinux.conf" <<EOF
DEFAULT qing
TIMEOUT 0
LABEL qing
  LINUX /Image
  INITRD /initramfs.cpio.gz
  FDT /$DTB
  APPEND console=ttyS0,115200 init=/init
EOF
truncate -s "${BOOT_MB}M" "$W/boot.img"
mkfs.vfat -F 32 -n QING "$W/boot.img" >/dev/null
mmd -i "$W/boot.img" ::/extlinux
mcopy -i "$W/boot.img" "$W/extlinux.conf" ::/extlinux/extlinux.conf
mcopy -i "$W/boot.img" "$OUT/Image" "$OUT/initramfs.cpio.gz" "$OUT/$DTB" ::/

# 分区 2：状态盘。qinit 按卷标 qing-state 找它，数据盘在它的根上。
mkdir -p "$W/state"
# 真设备用的那份数据盘（字体，没有测试录音），qinit 认的名字是 qing-data.squashfs。和 UNO Q 的 install.sh 一样。
[ -f "$OUT/qing-data-device.squashfs" ] && cp "$OUT/qing-data-device.squashfs" "$W/state/qing-data.squashfs"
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
dd if="$OUT/u-boot-$DDR.bin" of="$IMG" bs=1024 seek=8 conv=notrunc status=none
dd if="$W/boot.img" of="$IMG" bs=1M seek=16 conv=notrunc status=none
dd if="$W/state.img" of="$IMG" bs=512 seek="$START2" conv=notrunc status=none
echo "   SD 卡镜像 $IMG（$(du -h "$IMG" | cut -f1)，屏 $PANEL，内存 $DDR）"
