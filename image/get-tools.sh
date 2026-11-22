#!/usr/bin/env bash
# 工具盘（ADR 0054）：工作区里的进程能用的程序。现在只有静态的 busybox。
# 在 qing-build 容器里跑。产品配置写了 [workspace]，image/build.sh 调它，把产物放进 initramfs 的 /tools。
#
#   image/get-tools.sh <arm64|riscv64|x86_64>     # 产物 image/out/tools/<架构>/bin
set -euo pipefail
cd "$(dirname "$0")/.."
A=${1:?架构：arm64、riscv64 或 x86_64}
case "$A" in
  arm64)   GNU=aarch64 ;;
  riscv64) GNU=riscv64 ;;
  x86_64)  GNU=x86_64 ;;
  *) echo "不认识的架构 $A" >&2; exit 1 ;;
esac
# 容器的架构和目标一样就本机编，不一样用交叉的 gcc（image/docker/Dockerfile 里装了）。
CROSS=; [ "$(uname -m)" = "$GNU" ] || CROSS=$GNU-linux-gnu-
OUT=image/out/tools/$A
SRC=$PWD/image/out/tools-src
BB=1.36.1
if [ -x "$OUT/bin/busybox" ]; then
  echo "   已有 $OUT/bin/busybox（删掉它就会重做）"
  exit 0
fi
mkdir -p "$OUT/bin" "$SRC"
if [ ! -f "$SRC/busybox-$BB/Makefile" ]; then
  # 容器里没有 bzip2：用 python 解开。
  curl -sSL "https://busybox.net/downloads/busybox-$BB.tar.bz2" \
    | python3 -c 'import bz2,sys; sys.stdout.buffer.write(bz2.decompress(sys.stdin.buffer.read()))' \
    | tar -x -C "$SRC"
fi
B=$SRC/build-$A
mkdir -p "$B"
mk() { make -s -C "$SRC/busybox-$BB" O="$B" CROSS_COMPILE="$CROSS" "$@"; }
mk defconfig >/dev/null
# 静态编。tc 跟新内核头文件编不过，不要。x86 的 SHA 指令那两段交叉编不过，也不要。
sed -i -e 's/^# CONFIG_STATIC is not set/CONFIG_STATIC=y/' -e 's/^CONFIG_TC=y/# CONFIG_TC is not set/' \
  -e 's/^CONFIG_SHA1_HWACCEL=y/# CONFIG_SHA1_HWACCEL is not set/' -e 's/^CONFIG_SHA256_HWACCEL=y/# CONFIG_SHA256_HWACCEL is not set/' "$B/.config"
mk -j"$(nproc)" busybox busybox.links >/dev/null 2>&1 || mk busybox busybox.links 2>&1 | tail -20
cp "$B/busybox" "$OUT/bin/busybox"
# 每个命令一个链接。交叉编的跑不了 busybox --list，用编出来的名单。
for applet in $(sed 's|.*/||' "$B/busybox.links"); do
  [ -e "$OUT/bin/$applet" ] || ln -s busybox "$OUT/bin/$applet"
done
echo "   编好 $OUT/bin/busybox（$(du -h "$OUT/bin/busybox" | cut -f1)，静态，$(ls "$OUT/bin" | wc -l) 个命令）"
