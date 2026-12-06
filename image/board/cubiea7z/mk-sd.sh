#!/usr/bin/env bash
# 把板子 cubiea7z 的产物拼成一张 SD 卡的镜像。build.sh 和 image/build.sh 跑完以后跑（docker 的 build.sh 会调它）。
#
#   image/board/cubiea7z/mk-sd.sh <输出目录>
#
# 卡上的样子：
#   0          MBR
#   128 KiB    厂商的 boot0；12 MiB 处是厂商的 U-Boot 包（BL31、U-Boot 2018.07）。
#              这一段从 Radxa 的官方镜像里取（versions.sh 的 RADXA_IMG），不进仓库：厂商没给再分发的许可。
#   16 MiB     两个槽还剩几次，A 份；20 MiB 是 B 份（ADR 0060）。boot.scr 第一次开机时写，出厂是空的。
#              各占一个 4 MiB 的擦除单元。分区 3（类型 0xDA，没有文件系统）盖住这 8 MiB，qbootenv 照它找。
#   24 MiB 起  分区 1，FAT32，卷标 QING：boot.scr，a/ 和 b/ 两个槽。
#              槽里是 Image、initramfs.cpio.gz、qing-cubie-a7z.dtb、qing-data.squashfs。出厂只写 a。
#   紧接着     分区 2，ext4，卷标 qing-state：状态盘
# 产物 <输出目录>/qing-cubiea7z.img。写卡：dd if=qing-cubiea7z.img of=/dev/rdiskN bs=4m（先 diskutil list 看清是哪块）。
# 这张卡上的是镜像，不能再分发：里面有厂商的二进制。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=versions.sh
. "$HERE/versions.sh"
OUT=$(realpath -m "${1:?输出目录}")
SRC=$(realpath -m "${A7Z_SRC:-$HERE/../../out/cubiea7z-src}")
DTB=qing-cubie-a7z.dtb
for f in Image initramfs.cpio.gz "$DTB"; do
  [ -f "$OUT/$f" ] || { echo "没有 $OUT/$f：先跑 BOARD=cubiea7z ARCH=arm64 image/docker/build.sh" >&2; exit 1; }
done
BOOT_MB=${BOOT_MB:-256}
STATE_MB=${STATE_MB:-1024}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

# 厂商的引导区：官方镜像的前 16 MiB，有了就不再取。只用 128 KiB 以后那段（前面是官方镜像的 GPT）。
VENDOR=$SRC/vendor-boot-16m.bin
if [ ! -s "$VENDOR" ]; then
  img=$SRC/dl/$RADXA_IMG
  mkdir -p "$SRC/dl"
  [ -s "$img" ] || { echo "   下 Radxa 的官方镜像（约 1.1 GB，只取它的引导区）"; curl -fsSL --retry 3 -o "$img.part" "$RADXA_IMG_URL"; mv "$img.part" "$img"; }
  echo "$RADXA_IMG_SHA512  $img" | sha512sum -c --quiet || { echo "   散列不对：$img" >&2; exit 1; }
  xz -dc "$img" 2>/dev/null | head -c $((16 * 1024 * 1024)) > "$VENDOR.part" || true
  [ "$(stat -c %s "$VENDOR.part")" = $((16 * 1024 * 1024)) ] || { echo "   官方镜像的前 16 MiB 没取全" >&2; exit 1; }
  # 认一下：128 KiB 处是 boot0（eGON.BT0），12 MiB 处是 U-Boot 包（sunxi-package）。
  [ "$(dd if="$VENDOR.part" bs=1 skip=$((128 * 1024 + 4)) count=8 status=none)" = eGON.BT0 ] || { echo "   128 KiB 处不是 boot0" >&2; exit 1; }
  [ "$(dd if="$VENDOR.part" bs=1 skip=$((12 * 1024 * 1024)) count=13 status=none)" = sunxi-package ] || { echo "   12 MiB 处不是 U-Boot 包" >&2; exit 1; }
  mv "$VENDOR.part" "$VENDOR"
fi

# 分区 1：FAT32。boot.scr 起槽 a（boot.cmd）。编 boot.scr 用 rg34xxsp 那份 mkscr.py（容器里没有 mkimage）。
python3 -I "$HERE/../rg34xxsp/mkscr.py" "$HERE/boot.cmd" "$W/boot.scr"
truncate -s "${BOOT_MB}M" "$W/boot.img"
mkfs.vfat -F 32 -n QING "$W/boot.img" >/dev/null
mcopy -i "$W/boot.img" "$W/boot.scr" ::/boot.scr
mmd -i "$W/boot.img" ::/a ::/b
mcopy -i "$W/boot.img" "$OUT/Image" "$OUT/initramfs.cpio.gz" "$OUT/$DTB" ::/a/
[ -f "$OUT/qing-data-device.squashfs" ] && mcopy -i "$W/boot.img" "$OUT/qing-data-device.squashfs" ::/a/qing-data.squashfs

# 分区 2：状态盘。qinit 按卷标 qing-state 找它。
mkdir -p "$W/state"
truncate -s "${STATE_MB}M" "$W/state.img"
mkfs.ext4 -q -F -L qing-state -d "$W/state" "$W/state.img"

# 拼起来：MBR 自己写（照 rg34xxsp），分区都从整 MiB 开始。分区 1 标成可启动：U-Boot 的 distro boot 先找它。
# 分区 3 放在表的第三项，号不跟着位置走：分区 1、2 的号和别的板子一样。
IMG=$OUT/qing-cubiea7z.img
START1=$((24 * 2048)); SIZE1=$((BOOT_MB * 2048)); START2=$((START1 + SIZE1)); SIZE2=$((STATE_MB * 2048))
rm -f "$IMG"; truncate -s $(((START2 + SIZE2) * 512)) "$IMG"
python3 -I - "$IMG" "$START1" "$SIZE1" "$START2" "$SIZE2" <<'PY'
import struct, sys
img, s1, n1, s2, n2 = sys.argv[1], *map(int, sys.argv[2:])
def entry(boot, kind, start, size):
    return struct.pack("<B3sB3sII", 0x80 if boot else 0, b"\xfe\xff\xff", kind, b"\xfe\xff\xff", start, size)
mbr = bytearray(512)
mbr[440:444] = struct.pack("<I", 0x51494E47)   # 磁盘号 "QING"
mbr[446:462] = entry(True, 0x0C, s1, n1)       # FAT32（LBA）
mbr[462:478] = entry(False, 0x83, s2, n2)      # Linux
mbr[478:494] = entry(False, 0xDA, 16 * 2048, 8 * 2048)   # 次数的两份（boot.cmd、qbootenv::raw）
mbr[510:512] = b"\x55\xaa"
with open(img, "r+b") as f:
    f.write(mbr)
PY
dd if="$VENDOR" of="$IMG" bs=1024 skip=128 seek=128 conv=notrunc status=none
dd if="$W/boot.img" of="$IMG" bs=512 seek="$START1" conv=notrunc status=none
dd if="$W/state.img" of="$IMG" bs=512 seek="$START2" conv=notrunc status=none
echo "   SD 卡镜像 $IMG（$(du -h "$IMG" | cut -f1)）"
