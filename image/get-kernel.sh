#!/usr/bin/env bash
# 擎的内核：从 Linux 源码按 image/kernel.config 编一个，只开要用的。
#
#   image/get-kernel.sh <输出目录>
#
# 环境变量：
#   QING_KERNEL=<bzImage 路径>   直接用现成的，不编
#   QING_KERNEL=ubuntu           偷懒：从 Ubuntu 的内核包里抽一个通用内核（15 MB，几十秒）
#   KERNEL_VERSION=v7.3          编哪个版本（默认是 image/kernel-version.sh 里的，所有板子同一个，docs/adr/0059）
#   KERNEL_SRC=<目录>            源码放哪（默认 <输出目录>/linux，没有就从 GitHub 浅克隆）
#   ARCH=arm64                   板子（Arduino UNO Q）：主线（版本同上）加 image/board/unoq/patches，2026-11-28 从高通的 qcom-7.2 换过来（docs/adr/0059）。
#                                配置是 defconfig + board/unoq 的 qcom.config + prune.config + kernel.config，
#                                产物 <输出目录>/Image 和 qrb2210-arduino-imola.dtb；要 gcc-aarch64-linux-gnu。
#                                退回 qcom-7.2：image/board/unoq/versions.sh 里 UNOQ_KERNEL=qcom-7.2
#   ARCH=armv7                   32 位 ARM，只给 QEMU 的 virt：kernel.config 去掉 x86 的几项，接上 kernel-armv7.config，
#                                产物 <输出目录>/zImage；要 gcc-arm-linux-gnueabihf
#
# 产物：<输出目录>/vmlinuz，约 2.6 MB。源码树和编译结果留在 KERNEL_SRC，改配置重编只要增量。

set -euo pipefail
OUT=${1:?输出目录}
HERE=$(cd "$(dirname "$0")" && pwd)
CONFIG=$HERE/kernel.config
# shellcheck source=kernel-version.sh
. "$HERE/kernel-version.sh"
# shellcheck source=kernel-inputs.sh
. "$HERE/kernel-inputs.sh"
VERSION=${KERNEL_VERSION:-$QING_LINUX_TAG}
SRC=${KERNEL_SRC:-$HERE/out/linux}   # 源码树放在 qingos 的 image/out 下，不跟着输出目录走（QING_OUT）
mkdir -p "$OUT"

# 已有的源码树是别的版本（换过 kernel-version.sh）：取要的那个版本换过去，旧的编译结果清掉。
switch_version() {
  [ -f "$1/Makefile" ] || return 0
  local have
  have=v$(sed -n 's/^VERSION = //p' "$1/Makefile" | head -1).$(sed -n 's/^PATCHLEVEL = //p' "$1/Makefile" | head -1)
  [ "$have" = "$VERSION" ] && return 0
  echo "   源码树是 $have，换成 $VERSION"
  git -C "$1" fetch -q --depth 1 origin tag "$VERSION"
  git -C "$1" checkout -q -f --detach "$VERSION"
  git -C "$1" clean -q -fdx
}

if [ "${ARCH:-}" = arm64 ]; then
  DTB=qrb2210-arduino-imola.dtb
  if [ -f "$OUT/$DTB" ] && kernel_fresh "$OUT/Image" "$HERE/board/unoq" "$HERE/kernel-version.sh"; then
    echo "   已有 $OUT/Image，编它的文件没变"
    exit 0
  fi
  # 源码树和 x86 的那份并排放在 image/out 下，不跟着输出目录走（输出目录是 image/out/unoq）。
  BD=$HERE/board/unoq
  # shellcheck source=board/unoq/versions.sh
  . "$BD/versions.sh"
  OUT=$(realpath -m "$OUT")
  export ARCH=arm64 CROSS_COMPILE=${CROSS_COMPILE:-aarch64-linux-gnu-}
  if [ "$UNOQ_KERNEL" = qcom-7.2 ]; then
    # 退路：高通的整棵树，配置片段在树里（2026-11-28 以前一直是这样）。
    SRC=$(realpath -m "${KERNEL_SRC:-$HERE/out/linux-qcom}")
    if [ ! -f "$SRC/Makefile" ]; then
      echo "   拉源码 qualcomm-linux/kernel qcom-7.2（浅克隆，约 2 GB）"
      git clone -q --depth 1 --branch qcom-7.2 https://github.com/qualcomm-linux/kernel "$SRC"
    fi
    B=$SRC/build-unoq
    echo "   配置：defconfig + qcom.config + prune.config（树里的）+ board/unoq/kernel.config"
    make -s -C "$SRC" O="$B" defconfig qcom.config prune.config >/dev/null
    # 7.3 改过名的选项换回 7.2 的名字。
    sed 's/^CONFIG_HW_RANDOM_QCOM=/CONFIG_CRYPTO_DEV_QCOM_RNG=/' "$BD/kernel.config" > "$B/qing-board.config"
    "$SRC/scripts/kconfig/merge_config.sh" -m -O "$B" "$B/.config" "$B/qing-board.config" >/dev/null
  else
    SRC=$(realpath -m "${KERNEL_SRC:-$HERE/out/linux-unoq}")
    switch_version "$SRC"
    if [ ! -f "$SRC/Makefile" ]; then
      echo "   拉源码 linux $VERSION（浅克隆，约 300 MB）"
      git clone -q --depth 1 --branch "$VERSION" "$QING_LINUX_GIT" "$SRC"
    fi
    # 补丁打过的跳过；既打不上又不是打过的，停下。
    for p in "$BD"/patches/*.patch; do
      if git -C "$SRC" apply --check "$p" 2>/dev/null; then
        git -C "$SRC" apply "$p"; echo "   补丁 $(basename "$p")"
      elif ! git -C "$SRC" apply --check --reverse "$p" 2>/dev/null; then
        echo "   补丁 $(basename "$p") 打不上 $VERSION" >&2; exit 1
      fi
    done
    B=$SRC/build-unoq
    echo "   配置：defconfig + board/unoq 的 qcom.config + prune.config + kernel.config"
    make -s -C "$SRC" O="$B" defconfig >/dev/null
    cp "$BD/kernel.config" "$B/qing-board.config"
    "$SRC/scripts/kconfig/merge_config.sh" -m -O "$B" "$B/.config" "$BD/qcom.config" "$BD/prune.config" "$B/qing-board.config" >/dev/null
  fi
  make -s -C "$SRC" O="$B" olddefconfig >/dev/null
  missing=0
  for key in $(grep '^CONFIG_.*=y' "$B/qing-board.config" | sed 's/=y//'); do
    grep -q "^$key=y" "$B/.config" || { echo "   没开上：$key" >&2; missing=1; }
  done
  [ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }
  JOBS=${JOBS:-$(nproc)}
  echo "   编译（-j$JOBS，Image 和 $DTB；两核要一个多小时）"
  make -s -C "$SRC" O="$B" -j"$JOBS" Image "qcom/$DTB"
  cp "$B/arch/arm64/boot/Image" "$OUT/Image"
  cp "$B/arch/arm64/boot/dts/qcom/$DTB" "$OUT/$DTB"
  # 擎自己的设备树（board/unoq/*.dts）：-host 是退路（USB 硬写成主机），-screen 带板子自己的屏。用内核自己的 dtc。
  for dts in "$HERE"/board/unoq/*.dts; do
    name=$(basename "$dts" .dts)
    if cpp -nostdinc -I "$SRC/include" -I "$SRC/arch/arm64/boot/dts" -undef -D__DTS__ -x assembler-with-cpp "$dts" \
      | "$B/scripts/dtc/dtc" -I dts -O dtb -i "$SRC/arch/arm64/boot/dts/qcom" -o "$OUT/$name.dtb" - 2>"$OUT/$name.dtc.log"; then
      echo "   设备树：$name.dtb"
    else
      echo "   设备树 $name 没编出来：" >&2; head -5 "$OUT/$name.dtc.log" >&2; exit 1
    fi
  done
  kernel_stamp "$OUT/Image" "$HERE/board/unoq" "$HERE/kernel-version.sh"
  echo "   Image $(du -h "$OUT/Image" | cut -f1)，$DTB $(du -h "$OUT/$DTB" | cut -f1)"
  exit 0
fi


if [ "${ARCH:-}" = armv7 ]; then
  if kernel_fresh "$OUT/zImage" "$CONFIG" "$HERE/kernel-armv7.config" "$HERE/kernel-version.sh"; then
    echo "   已有 $OUT/zImage，编它的文件没变"
    exit 0
  fi
  SRC=$(realpath -m "$SRC")
  OUT=$(realpath -m "$OUT")
  switch_version "$SRC"
  if [ ! -f "$SRC/Makefile" ]; then
    echo "   拉源码 linux $VERSION（浅克隆，约 300 MB）"
    git clone -q --depth 1 --branch "$VERSION" https://github.com/torvalds/linux "$SRC"
  fi
  export ARCH=arm CROSS_COMPILE=${CROSS_COMPILE:-arm-linux-gnueabihf-}
  # 编在源码树外面：x86 的那份编在树里，两边不混。
  B=$SRC/build-armv7
  mkdir -p "$B"
  # x86 才有的几项去掉（64 位、8250 串口、ACPI、PNP、KVM 客户机、CMOS 时钟），再接上 armv7 的。
  grep -v -E '^CONFIG_(64BIT|SERIAL_8250|SERIAL_8250_CONSOLE|SERIAL_8250_PNP|PNP|PNPACPI|ACPI|X86_PM_TIMER|HYPERVISOR_GUEST|PARAVIRT|KVM_GUEST|RTC_DRV_CMOS)=' "$CONFIG" > "$B/qing.config"
  cat "$HERE/kernel-armv7.config" >> "$B/qing.config"
  echo "   配置：allnoconfig + kernel.config（去掉 x86 的）+ kernel-armv7.config"
  make -s -C "$SRC" O="$B" KCONFIG_ALLCONFIG="$B/qing.config" allnoconfig
  missing=0
  for key in $(grep '^CONFIG_.*=y' "$B/qing.config" | sed 's/=y//'); do
    grep -q "^$key=y" "$B/.config" || { echo "   没开上：$key" >&2; missing=1; }
  done
  [ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }
  JOBS=${JOBS:-$(nproc)}
  echo "   编译（-j$JOBS）"
  make -s -C "$SRC" O="$B" -j"$JOBS" zImage
  cp "$B/arch/arm/boot/zImage" "$OUT/zImage"
  kernel_stamp "$OUT/zImage" "$CONFIG" "$HERE/kernel-armv7.config" "$HERE/kernel-version.sh"
  echo "   zImage $(du -h "$OUT/zImage" | cut -f1)，$(grep -c '=y' "$B/.config") 个选项"
  exit 0
fi

# QING_KERNEL 给的是现成的内核，不按输入判断。
if [ -f "$OUT/vmlinuz" ] && { [ -n "${QING_KERNEL:-}" ] || kernel_fresh "$OUT/vmlinuz" "$CONFIG" "$HERE/kernel-version.sh"; }; then
  echo "   已有 $OUT/vmlinuz，编它的文件没变"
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

switch_version "$SRC"
if [ ! -f "$SRC/Makefile" ]; then
  echo "   拉源码 linux $VERSION（浅克隆，约 300 MB）"
  git clone -q --depth 1 --branch "$VERSION" https://github.com/torvalds/linux "$SRC"
fi

# 解压内核的那段代码（arch/x86/boot/compressed）自己不写 -march，跟着 GCC 的默认走。Ubuntu 的 amd64v3 包里，
# GCC 默认按 x86-64-v3 编：那段代码带上 BMI2 指令，QEMU 的 Nehalem 不认识，一行没输出就停了（2027-01-01）。
# 放在 CC 里，内核自己写的 -march 在后面，照样算数。
KCC="${CROSS_COMPILE:-}gcc -march=x86-64"
echo "   配置：allnoconfig + $(basename "$CONFIG")"
make -s -C "$SRC" CC="$KCC" KCONFIG_ALLCONFIG="$CONFIG" allnoconfig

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
make -s -C "$SRC" CC="$KCC" -j"$JOBS" bzImage
cp "$SRC/arch/x86/boot/bzImage" "$OUT/vmlinuz"
kernel_stamp "$OUT/vmlinuz" "$CONFIG" "$HERE/kernel-version.sh"
echo "   vmlinuz $(du -h "$OUT/vmlinuz" | cut -f1)，$(grep -c '=y' "$SRC/.config") 个选项"
