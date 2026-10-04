#!/usr/bin/env bash
# 拿一个能在 QEMU 里跑的内核。
#
# 现在从 Ubuntu 的内核包里抽 vmlinuz 出来——通用内核，串口控制台、initramfs、cgroup2 都有，
# 不用自己编，几十秒搞定。等上板子再换成自己裁的主线内核（Buildroot）。
#
# 用法：image/get-kernel.sh <输出目录>

set -euo pipefail
OUT=${1:?输出目录}
mkdir -p "$OUT/kernel"

if [ -f "$OUT/vmlinuz" ]; then
  echo "   已有 $OUT/vmlinuz"
  exit 0
fi

if [ -n "${QING_KERNEL:-}" ]; then
  cp "$QING_KERNEL" "$OUT/vmlinuz"
  echo "   用了 QING_KERNEL=$QING_KERNEL"
  exit 0
fi

cd "$OUT/kernel"
# linux-image-virtual 是个元包，指向当前的 generic 内核；把真正的那个包名找出来。
PKG=$(apt-cache depends linux-image-virtual 2>/dev/null | awk '/Depends: linux-image-[0-9]/ {print $2; exit}')
if [ -z "$PKG" ]; then
  echo "   找不到内核包；装 apt 或设 QING_KERNEL=<vmlinuz 路径>" >&2
  exit 1
fi
echo "   下载 $PKG"
apt-get download "$PKG" >/dev/null 2>&1
DEB=$(ls linux-image-*.deb | head -1)
dpkg-deb -x "$DEB" x
cp x/boot/vmlinuz-* ../vmlinuz
cd ..
rm -rf kernel
echo "   $(ls vmlinuz)"
