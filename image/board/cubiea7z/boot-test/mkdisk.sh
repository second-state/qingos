#!/bin/sh
# 做一块盘，照 mk-sd.sh 的样子：次数的两份在 16 MiB、20 MiB（分区 3 盖住它们），分区 1 从 24 MiB 起，FAT32，
# 里面 boot.scr 和 a/、b/ 两个槽（假文件）。用法：mkdisk.sh <disk.img> <boot.cmd>
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
IMG=$1; CMD=$2
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
python3 -I "$HERE/../../rg34xxsp/mkscr.py" "$CMD" "$W/boot.scr"
for s in a b; do
  head -c 1048576 /dev/urandom > "$W/Image.$s"
  head -c 65536 /dev/urandom > "$W/initramfs.$s"
  head -c 4096 /dev/urandom > "$W/dtb.$s"
done
START=$((24 * 2048)); SIZE=$((64 * 2048))
rm -f "$IMG"; truncate -s $(((START + SIZE) * 512)) "$IMG"
python3 -I - "$IMG" "$START" "$SIZE" <<'PY'
import struct, sys
img, s1, n1 = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
def entry(boot, kind, start, size):
    return struct.pack("<B3sB3sII", 0x80 if boot else 0, b"\xfe\xff\xff", kind, b"\xfe\xff\xff", start, size)
mbr = bytearray(512)
mbr[446:462] = entry(True, 0x0C, s1, n1)
mbr[478:494] = entry(False, 0xDA, 16 * 2048, 8 * 2048)
mbr[510:512] = b"\x55\xaa"
open(img, "r+b").write(mbr)
PY
P="$IMG@@$((START * 512))"
mformat -i "$P" -F -T $SIZE -h 64 -s 32 -v QING ::
mcopy -i "$P" "$W/boot.scr" ::/boot.scr
mmd -i "$P" ::/a ::/b
for s in a b; do
  mcopy -i "$P" "$W/Image.$s" ::/$s/Image
  mcopy -i "$P" "$W/initramfs.$s" ::/$s/initramfs.cpio.gz
  mcopy -i "$P" "$W/dtb.$s" ::/$s/qing-cubie-a7z.dtb
done
