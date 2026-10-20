#!/usr/bin/env bash
# 开发盘里的工具：静态编 busybox 和 strace，只给开发者模式下串口上的 shell 用（docs/adr/0010），不进设备用的数据盘。
# 在 qing-build 容器里跑（ARCH=arm64 image/docker/build.sh 会调它）；产物 image/out/dev/bin，image/build.sh 打成 qing-dev.squashfs。
#
#   image/get-devtools.sh [输出目录]        # 默认 image/out/dev
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-image/out/dev}
SRC=image/out/devtools-src
mkdir -p "$OUT/bin" "$SRC"

BB=1.36.1
if [ -x "$OUT/bin/busybox" ]; then
  echo "   已有 $OUT/bin/busybox（删掉它就会重做）"
else
  if [ ! -f "$SRC/busybox-$BB/Makefile" ]; then
    # 容器里没有 bzip2：用 python 解开。
    curl -sSL "https://busybox.net/downloads/busybox-$BB.tar.bz2" \
      | python3 -c 'import bz2,sys; sys.stdout.buffer.write(bz2.decompress(sys.stdin.buffer.read()))' \
      | tar -x -C "$SRC"
  fi
  ( cd "$SRC/busybox-$BB"
    make -s defconfig >/dev/null
    # 静态编；tc 跟新内核头文件编不过，不要。
    sed -i -e 's/^# CONFIG_STATIC is not set/CONFIG_STATIC=y/' -e 's/^CONFIG_TC=y/# CONFIG_TC is not set/' .config
    make -s -j"$(nproc)" >/dev/null 2>&1 || make -j"$(nproc)" 2>&1 | tail -20
  )
  cp "$SRC/busybox-$BB/busybox" "$OUT/bin/busybox"
  echo "   编好 $OUT/bin/busybox（$(du -h "$OUT/bin/busybox" | cut -f1)，静态）"
fi
# 每个命令一个链接：ls、cat、dmesg、ps、ip……
for applet in $("$OUT/bin/busybox" --list); do
  [ -e "$OUT/bin/$applet" ] || ln -s busybox "$OUT/bin/$applet"
done

ST=6.11
if [ -x "$OUT/bin/strace" ]; then
  echo "   已有 $OUT/bin/strace（删掉它就会重做）"
else
  if [ ! -f "$SRC/strace-$ST/configure" ]; then
    curl -sSL "https://github.com/strace/strace/releases/download/v$ST/strace-$ST.tar.xz" | tar -xJ -C "$SRC"
  fi
  ( cd "$SRC/strace-$ST"
    ./configure -q --enable-mpers=no LDFLAGS=-static >/dev/null
    make -s -j"$(nproc)" >/dev/null
  )
  strip -o "$OUT/bin/strace" "$SRC/strace-$ST/src/strace"
  echo "   编好 $OUT/bin/strace（$(du -h "$OUT/bin/strace" | cut -f1)，静态）"
fi
