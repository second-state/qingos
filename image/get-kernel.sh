#!/usr/bin/env bash
# 擎的内核：从 Linux 源码按 image/kernel.config 编一个，只开要用的。
#
#   image/get-kernel.sh <输出目录>
#
# 环境变量：
#   QING_KERNEL=<bzImage 路径>   直接用现成的，不编
#   QING_KERNEL=ubuntu           偷懒：从 Ubuntu 的内核包里抽一个通用内核（15 MB，几十秒）
#   KERNEL_VERSION=v6.18         编哪个版本（默认 v6.18）
#   KERNEL_SRC=<目录>            源码放哪（默认 <输出目录>/linux，没有就从 GitHub 浅克隆）
#
# 产物：<输出目录>/vmlinuz，约 2.6 MB。源码树和编译结果留在 KERNEL_SRC，改配置重编只要增量。

set -euo pipefail
OUT=${1:?输出目录}
HERE=$(cd "$(dirname "$0")" && pwd)
CONFIG=$HERE/kernel.config
VERSION=${KERNEL_VERSION:-v6.18}
SRC=${KERNEL_SRC:-$OUT/linux}
mkdir -p "$OUT"

if [ -f "$OUT/vmlinuz" ]; then
  echo "   已有 $OUT/vmlinuz（删掉它就会重做）"
  exit 0
fi

case "${QING_KERNEL:-}" in
  "") ;;
  ubuntu)
    echo "   从 Ubuntu 内核包里抽（通用内核，只是凑合）"
    mkdir -p "$OUT/kernel" && cd "$OUT/kernel"
    PKG=$(apt-cache depends linux-image-virtual 2>/dev/null | awk '/Depends: linux-image-[0-9]/ {print $2; exit}')
    [ -n "$PKG" ] || { echo "   找不到内核包" >&2; exit 1; }
    apt-get download "$PKG" >/dev/null 2>&1
    dpkg-deb -x linux-image-*.deb x && cp x/boot/vmlinuz-* ../vmlinuz
    cd .. && rm -rf kernel
    exit 0 ;;
  *)
    cp "$QING_KERNEL" "$OUT/vmlinuz"
    echo "   用了 QING_KERNEL=$QING_KERNEL"
    exit 0 ;;
esac

if [ ! -f "$SRC/Makefile" ]; then
  echo "   拉源码 linux $VERSION（浅克隆，约 300 MB）"
  git clone -q --depth 1 --branch "$VERSION" https://github.com/torvalds/linux "$SRC"
fi

echo "   配置：allnoconfig + $(basename "$CONFIG")"
make -s -C "$SRC" KCONFIG_ALLCONFIG="$CONFIG" allnoconfig

# 配置里写了的选项必须都开着，少一个就是依赖没满足，别悄悄过去。
missing=0
while IFS= read -r line; do
  case "$line" in
    CONFIG_*=y)
      key=${line%%=*}
      grep -q "^$key=y" "$SRC/.config" || { echo "   没开上：$key" >&2; missing=1; } ;;
  esac
done < "$CONFIG"
[ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }

JOBS=${JOBS:-$(nproc)}
echo "   编译（-j$JOBS）"
make -s -C "$SRC" -j"$JOBS" bzImage
cp "$SRC/arch/x86/boot/bzImage" "$OUT/vmlinuz"
echo "   vmlinuz $(du -h "$OUT/vmlinuz" | cut -f1)，$(grep -c '=y' "$SRC/.config") 个选项"
