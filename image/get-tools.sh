#!/usr/bin/env bash
# 工具盘（ADR 0054）：工作区里的进程能用的程序。静态编的 Toybox 和 mksh，不用 busybox（许可证，ADR 0072）。
# Toybox 给命令（0BSD），mksh 给 sh（MirOS 许可证，要附版权声明：放在 share/licenses/mksh）。
# 开发盘（ADR 0010）也用这里编的这一份：image/get-devtools.sh 调它。
# 在 qing-build 容器里跑。产品配置写了 [workspace]，image/build.sh 调它，把产物放进 initramfs 的 /tools。
#
# 板子 kindlepw1 的第一段引导也用它（armv7，image/board/kindlepw1/build.sh）。
#
#   image/get-tools.sh <arm64|riscv64|x86_64|armv7>     # 产物 image/out/tools/<架构>/{bin,share}
set -euo pipefail
cd "$(dirname "$0")/.."
A=${1:?架构：arm64、riscv64、x86_64 或 armv7}
# M：这个架构的 uname -m。CC：容器里 zig 的 musl-cc。X：交叉的 binutils 的前缀。
case "$A" in
  arm64)   M=aarch64 CC=aarch64-linux-musl-cc X=aarch64-linux-gnu ;;
  riscv64) M=riscv64 CC=riscv64-linux-musl-cc X=riscv64-linux-gnu ;;
  x86_64)  M=x86_64  CC=x86_64-linux-musl-cc  X=x86_64-linux-gnu ;;
  armv7)   M=armv7l  CC=armv7-linux-musl-cc   X=arm-linux-gnueabihf ;;
  *) echo "不认识的架构 $A" >&2; exit 1 ;;
esac
OUT=image/out/tools/$A
# 各钉一个 release。源码用 git 取（landley.net、mirbsd.org 的源码包在云端会话里取不到），取完核对提交号。
TB=0.8.15
TB_COMMIT=a57b091d05ec366dcd4dd737784c03761cb6a4b1
MK=R59c
MK_COMMIT=8b6f1b53521283f667b0b7644899feaddaf08d71
# 版本和补丁（image/toybox/*.patch）变了就重编：记在 $OUT/stamp。
STAMP="$TB $MK $(cat image/toybox/*.patch | sha256sum | cut -c1-12)"
if [ -x "$OUT/bin/toybox" ] && [ -x "$OUT/bin/mksh" ] && [ "$(cat "$OUT/stamp" 2>/dev/null)" = "$STAMP" ]; then
  echo "   已有 $OUT/bin/toybox 和 mksh（删掉 $OUT 就会重做）"
  exit 0
fi
TOP=$PWD
SRCS=$TOP/image/out/tools-src
fetch() {  # 目录 地址 标签 提交号
  if [ ! -d "$1/.git" ]; then
    rm -rf "$1"; mkdir -p "$(dirname "$1")"
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$3" "$2" "$1"
  fi
  [ "$(git -C "$1" rev-parse HEAD)" = "$4" ] || { echo "$1 的提交号不对（要 $4）" >&2; exit 1; }
}
fetch "$SRCS/toybox-$TB" https://github.com/landley/toybox "$TB" "$TB_COMMIT"
fetch "$SRCS/mksh-$MK" https://github.com/MirBSD/mksh "mksh-$MK" "$MK_COMMIT"
# 用 musl 静态编：容器里 zig 的 musl-cc（image/docker/musl-cc.sh）。
# 不用 glibc：静态链进 glibc 要跟着 LGPL 走，许可证的事又回来了（ADR 0072）。
# strip 用 binutils 的：容器和目标同一架构就是本机的 strip，不一样用交叉的。
STRIP=strip; [ "$(uname -m)" = "$M" ] || STRIP=$X-strip
# armv7 的 musl-cc 带 -mcpu=cortex_a8。只预处理（-E）时 zig 不认这个写法，toybox 和 mksh 的配置都要预处理：
# 包一层，-E 时不带 -mcpu（预处理只用来看宏）。
if [ "$A" = armv7 ]; then
  mkdir -p "$SRCS"
  printf '%s\n' '#!/bin/sh' \
    'case " $* " in *" -E "*) exec /opt/zig/zig cc -target arm-linux-musleabihf -fno-sanitize=all "$@" ;; esac' \
    'exec armv7-linux-musl-cc "$@"' > "$SRCS/armv7-cc"
  chmod +x "$SRCS/armv7-cc"; CC=$SRCS/armv7-cc
fi
rm -rf "$OUT"; mkdir -p "$OUT/bin" "$OUT/share/licenses"

# ---- Toybox ----
# 每个架构一份源码的副本：toybox 把生成的文件放在源码目录里。
B=$SRCS/toybox-build-$A
rm -rf "$B"; cp -a "$SRCS/toybox-$TB" "$B"; rm -rf "$B/.git"
# 自己的补丁：设备上没有 /etc/passwd，id 这些查不到用户时印数字（补丁开头写了为什么）。
# 用 patch，不用 git apply：构建目录在 qingos 的仓库里面，git apply 会悄悄跳过。
for p in "$TOP"/image/toybox/*.patch; do patch -s -p1 -d "$B" < "$p"; done
# defconfig 不带 toys/pending 里的命令，要的这里打开：awk、tr、expr、diff、bc、xzcat、hexdump，
# 开发盘上调试用的 ip、route、lsof、vi、more、stty，验 Wi‑Fi 重连用的 dhcpd（image/wifi-reconnect-test.sh）。
# gzip 不在 pending 里，defconfig 也不带：tar 的 -z 要它。
# toysh（pending 里的 sh）不开：0.8.15 里它没有 read、getopts，set 不认 -- 和 -e。sh 用下面的 mksh。
for c in AWK TR EXPR DIFF BC XZCAT HEXDUMP IP ROUTE LSOF VI MORE STTY DHCPD GZIP; do echo "CONFIG_$c=y"; done > "$B/pending.config"
( cd "$B"
  export CC HOSTCC=gcc CROSS_COMPILE= LDFLAGS=--static STRIP="$STRIP -s -R .note* -R .comment"
  KCONFIG_ALLCONFIG=pending.config make -s defconfig >/dev/null
  make -s toybox >/dev/null 2>&1 || make toybox 2>&1 | tail -20
  [ -x toybox ] || { echo "toybox 没编出来" >&2; exit 1; }
  # 每个命令一个链接。交叉编的 toybox 在这里跑不了，名单用 toybox 自己编出来的（scripts/install.sh 用宿主机的编译器编 instlist）。
  PREFIX="$TOP/$OUT/bin" scripts/install.sh --symlink --force >/dev/null
)

# ---- mksh ----
B=$SRCS/mksh-build-$A
rm -rf "$B"; mkdir -p "$B"
( cd "$B"
  # Build.sh 只编、只链接，不跑编出来的程序：交叉编也行。-r 不出手册页。
  CC=$CC TARGET_OS=Linux LDFLAGS=-static sh "$SRCS/mksh-$MK/Build.sh" -r >build.log 2>&1 || { tail -20 build.log; exit 1; }
  [ -x mksh ] || { echo "mksh 没编出来" >&2; exit 1; }
)
"$STRIP" -o "$OUT/bin/mksh" "$B/mksh"
ln -sf mksh "$OUT/bin/sh"
# MirOS 许可证要求随二进制附上版权声明。从源码里抠：sh.h 那段是 mksh 自己的，strlcpy.c 那段是 ISC 的。
for f in sh.h strlcpy.c; do
  sed -n '/^\/\*-$/,/^ \*\/$/p' "$SRCS/mksh-$MK/$f"; echo
done > "$OUT/share/licenses/mksh"

# 核对：缺一个就停。第一行是要求的，后两行是工作区（crates/qmcp/src/workspace.rs）的脚本和模型常用的。
for c in sh grep awk sed find ps dmesg mount devmem \
         head tail tar gzip base64 cp mv rm mkdir dirname cat id wc ls sort tr cut xargs diff \
         test [ echo printf env ln chmod touch uname date sleep kill; do
  [ -L "$OUT/bin/$c" ] || { echo "工具盘里没有 $c" >&2; exit 1; }
done
grep -q 'Provided that these terms' "$OUT/share/licenses/mksh" || { echo "没抠到 mksh 的版权声明" >&2; exit 1; }
echo "$STAMP" > "$OUT/stamp"
echo "   编好 $OUT：Toybox $TB（$(du -h "$OUT/bin/toybox" | cut -f1)）、mksh $MK（$(du -h "$OUT/bin/mksh" | cut -f1)），静态，$(ls "$OUT/bin" | wc -l) 个命令"
