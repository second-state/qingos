#!/usr/bin/env bash
# 板子 cubiea7z（Radxa Cubie A7Z，全志 A733）：内核和设备树。引导链用厂商的，mk-sd.sh 从官方镜像里取。
# 在 qing-build 容器里跑，BOARD=cubiea7z ARCH=arm64 image/docker/build.sh 会调它。
#
#   image/board/cubiea7z/build.sh <输出目录>
#
# 产物（<输出目录> 里）：
#   Image                 内核（不压缩：厂商的 U-Boot 2018.07 的 booti 不会解压）
#   qing-cubie-a7z.dtb    主线的 A7Z 设备树加厂商引导链留的内存（qing-cubie-a7z.dts）
# 下载的包和源码树放 image/out/cubiea7z-src，第二次只增量。删掉 <输出目录>/Image 就重做。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=versions.sh
. "$HERE/versions.sh"
OUT=$(realpath -m "${1:?输出目录}")
SRC=$(realpath -m "${A7Z_SRC:-$HERE/../../out/cubiea7z-src}")
mkdir -p "$OUT" "$SRC/dl"
export CROSS_COMPILE=${CROSS_COMPILE:-aarch64-linux-gnu-}
JOBS=${JOBS:-$(nproc)}

# 下载到 $SRC/dl，有了就不再下，对一下散列。
fetch() {
  local url=$1 dst=$2 sha=$3
  if [ ! -s "$dst" ]; then
    curl -fsSL --retry 3 -o "$dst.part" "$url" || { echo "   下不来：$url" >&2; exit 1; }
    mv "$dst.part" "$dst"
  fi
  echo "$sha  $dst" | sha256sum -c --quiet || { echo "   散列不对：$dst" >&2; exit 1; }
}

# 解包到 $2。照 rg34xxsp：先解到容器自己的 /tmp 再拷；Mac 的盘不分大小写，只差大小写的那几个文件留不下，我们不编它们。
untar() {
  local t err; t=$(mktemp -d); err=$(mktemp)
  tar -xf "$1" -C "$t" --strip-components=1
  rm -rf "$2"; mkdir -p "$2"
  cp -a "$t/." "$2" 2>"$err" || true
  if grep -v "File exists" "$err" | grep -q .; then cat "$err" >&2; exit 1; fi
  rm -rf "$t" "$err"
}

if [ -f "$OUT/Image" ]; then
  echo "   已有 $OUT/Image（删掉它就会重做）"
  exit 0
fi

K=$SRC/linux-$LINUX_VERSION
if [ ! -f "$K/.qing-unpacked" ]; then
  echo "   内核源码 linux-$LINUX_VERSION"
  fetch "$LINUX_URL" "$SRC/dl/linux-$LINUX_VERSION.tar.xz" "$LINUX_SHA256"
  untar "$SRC/dl/linux-$LINUX_VERSION.tar.xz" "$K"
  touch "$K/.qing-unpacked"
fi
# A733 的补丁（linux-patches/，git format-patch 出的）：按文件名的顺序打，每个打一次，记在源码树里。
n=0
for p in "$HERE"/linux-patches/*.patch; do
  [ -f "$K/.qing-$(basename "$p")" ] && continue
  patch -d "$K" -p1 --batch --forward --quiet < "$p" || { echo "   补丁打不上：$(basename "$p")" >&2; exit 1; }
  touch "$K/.qing-$(basename "$p")"; n=$((n + 1))
done
[ "$n" = 0 ] || echo "   打了 $n 个 A733 的补丁"

B=$K/build
echo "   配置：defconfig + board/cubiea7z/kernel.config"
make -s -C "$K" O="$B" ARCH=arm64 defconfig >/dev/null
"$K/scripts/kconfig/merge_config.sh" -m -O "$B" "$B/.config" "$HERE/kernel.config" >/dev/null
make -s -C "$K" O="$B" ARCH=arm64 olddefconfig >/dev/null
missing=0
for key in $(grep '^CONFIG_.*=y' "$HERE/kernel.config" | sed 's/=y//'); do
  grep -q "^$key=y" "$B/.config" || { echo "   没开上：$key" >&2; missing=1; }
done
[ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }

echo "   编译（-j$JOBS）"
make -s -C "$K" O="$B" ARCH=arm64 -j"$JOBS" Image
# QingOS 自己的设备树：用内核自己的 dtc，包含路径和内核编设备树时一样。
dts=$HERE/qing-cubie-a7z.dts; name=$(basename "$dts" .dts)
if cpp -nostdinc -I "$K/include" -I "$K/arch/arm64/boot/dts" -I "$K/arch/arm64/boot/dts/allwinner" -undef -D__DTS__ -x assembler-with-cpp "$dts" \
  | "$B/scripts/dtc/dtc" -q -I dts -O dtb -i "$K/arch/arm64/boot/dts/allwinner" -o "$OUT/$name.dtb" - 2>"$OUT/$name.dtc.log"; then
  echo "   设备树：$name.dtb"; rm -f "$OUT/$name.dtc.log"
else
  echo "   设备树 $name 没编出来：" >&2; head -5 "$OUT/$name.dtc.log" >&2; exit 1
fi
cp "$B/arch/arm64/boot/Image" "$OUT/Image"
echo "   Image $(du -h "$OUT/Image" | cut -f1)"
