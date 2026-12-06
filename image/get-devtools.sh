#!/usr/bin/env bash
# 开发盘里的工具：静态编的 Toybox、mksh 和 strace，只给开发者模式下串口上的 shell 用（docs/adr/0010），不进设备用的数据盘。
# 开发盘随设备出货（install.sh 把它拷进状态盘），所以只放许可证上没有麻烦的：Toybox 是 0BSD，mksh 是 MirOS（附版权声明），strace 是 LGPL-2.1（附源码地址）（ADR 0069）。
# 在 qing-build 容器里跑（ARCH=arm64 image/docker/build.sh 会调它）；产物 image/out/dev/bin，image/build.sh 打成 qing-dev.squashfs。
#
#   image/get-devtools.sh [输出目录]        # 默认 image/out/dev；ARCH 默认 arm64（开发盘现在只有板子的 arm64）
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-image/out/dev}
A=${ARCH:-arm64}
case "$A" in
  arm64)   GNU=aarch64 ;;
  riscv64) GNU=riscv64 ;;
  x86_64)  GNU=x86_64 ;;
  *) echo "不认识的架构 $A" >&2; exit 1 ;;
esac
SRC=image/out/devtools-src
mkdir -p "$OUT/bin" "$SRC"

# Toybox 和 mksh：和工具盘是同一份（image/get-tools.sh 编）。以前的 busybox 和它的链接都清掉，strace 留着。
image/get-tools.sh "$A"
find "$OUT/bin" -mindepth 1 -maxdepth 1 ! -name strace -exec rm -rf {} +
rm -rf "$OUT/share"
cp -a "image/out/tools/$A/." "$OUT/"

ST=6.11
if [ -x "$OUT/bin/strace" ]; then
  echo "   已有 $OUT/bin/strace（删掉它就会重做）"
else
  if [ ! -f "$SRC/strace-$ST/configure" ]; then
    curl -sSL "https://github.com/strace/strace/releases/download/v$ST/strace-$ST.tar.xz" | tar -xJ -C "$SRC"
  fi
  # 用 musl 静态编，和 Toybox 一样：不把 glibc 静态链进来（ADR 0069）。容器和目标不同架构时交叉编。
  # zig 的编译器是 clang，警告比 gcc 多：不把警告当错。
  STRIP=strip; [ "$(uname -m)" = "$GNU" ] || STRIP=$GNU-linux-gnu-strip
  B=$SRC/strace-build-$A
  rm -rf "$B"; mkdir -p "$B"
  ( cd "$B"
    "../strace-$ST/configure" -q --host="$GNU-linux-musl" --enable-mpers=no --disable-gcc-Werror CC="$GNU-linux-musl-cc" LDFLAGS=-static >/dev/null
    make -s -j"$(nproc)" >/dev/null
  )
  "$STRIP" -o "$OUT/bin/strace" "$B/src/strace"
  echo "   编好 $OUT/bin/strace（$(du -h "$OUT/bin/strace" | cut -f1)，静态）"
fi
