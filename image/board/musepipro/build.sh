#!/usr/bin/env bash
# 板子 musepipro（SpacemiT MUSE Pi Pro）：内核、设备树、引导链（FSBL、OpenSBI、U-Boot）。
# 在 qing-build 容器里跑，BOARD=musepipro ARCH=riscv64 image/docker/build.sh 会调它。
#
#   image/board/musepipro/build.sh <输出目录>
#
# 产物（<输出目录> 里）：
#   Image                 内核（主线 7.3），驱动都编在里面，不装模块
#   k1-musepi-pro.dtb     设备树。机型目录里有 musepipro.dts 就编它（在板子的设备树上加这个机型的硬件），没有就是主线的。
#                         文件名不跟机型变：开机脚本、OTA、工具都认这一个名字
#   bootinfo_sd.bin       BROM 从 SD 卡第 0 字节读的头，说 FSBL 在哪
#   FSBL.bin              厂商 U-Boot 的 SPL（加了 BROM 认的头）
#   fw_dynamic.itb        厂商的 OpenSBI
#   u-boot.itb            厂商的 U-Boot（打开了 FAT 写，boot.scr 要存次数）
#   firmware/             内核要的固件（Wi‑Fi），进 initramfs 的 /lib/firmware
# 源码放 image/out/musepipro-src，第二次只增量。删掉 <输出目录> 里的哪个产物就重做哪一样。
# 内核在原版上打 patches/ 里的补丁（还没进主线的驱动和设备树），补丁变了要删掉 Image 重做。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=versions.sh
. "$HERE/versions.sh"
# shellcheck source=../../kernel-inputs.sh
. "$HERE/../../kernel-inputs.sh"
OUT=$(realpath -m "${1:?输出目录}")
SRC=$(realpath -m "${MP_SRC:-$HERE/../../out/musepipro-src}")
mkdir -p "$OUT" "$SRC"
export CROSS_COMPILE=${CROSS_COMPILE:-riscv64-linux-gnu-}
JOBS=${JOBS:-$(nproc)}

# 取一个仓库的某个提交（浅取）。已经是这个提交就不动。
checkout() {
  local git=$1 rev=$2 dir=$3
  if [ "$(git -C "$dir" rev-parse HEAD 2>/dev/null)" != "$rev" ]; then
    rm -rf "$dir"; mkdir -p "$dir"
    git -C "$dir" init -q
    git -C "$dir" fetch -q --depth 1 "$git" "$rev"
    git -C "$dir" -c advice.detachedHead=false checkout -q FETCH_HEAD
  fi
}

# ---- 内核 ----
K=$SRC/linux-$LINUX_TAG
B=$K/build-musepipro
if ! kernel_fresh "$OUT/Image" "$HERE" "$HERE/../../kernel-version.sh"; then
  if [ ! -f "$K/Makefile" ]; then
    echo "   内核源码 $LINUX_TAG（浅克隆）"
    git clone -q --depth 1 --branch "$LINUX_TAG" "$LINUX_GIT" "$K"
  fi
  # 打补丁（patches/README.md）。补丁变了就回到原版重打：源码树里只有原版加这些补丁。
  PATCHES=$(cat "$HERE"/patches/*.patch 2>/dev/null | sha256sum | cut -c1-16)
  if [ "$(cat "$K/.qing-patches" 2>/dev/null)" != "$PATCHES" ]; then
    git -C "$K" checkout -q -f --detach "$LINUX_TAG"
    git -C "$K" clean -q -f -d -x -e build-musepipro -e build-check
    for p in "$HERE"/patches/*.patch; do
      [ -f "$p" ] || continue
      echo "   补丁 $(basename "$p")"
      git -C "$K" apply "$p"
    done
    echo "$PATCHES" > "$K/.qing-patches"
  fi
  echo "   配置：defconfig + board/musepipro/kernel.config"
  make -s -C "$K" O="$B" ARCH=riscv defconfig >/dev/null
  "$K/scripts/kconfig/merge_config.sh" -m -O "$B" "$B/.config" "$HERE/kernel.config" >/dev/null
  make -s -C "$K" O="$B" ARCH=riscv olddefconfig >/dev/null
  missing=0
  for key in $(grep '^CONFIG_.*=y' "$HERE/kernel.config" | sed 's/=y//'); do
    grep -q "^$key=y" "$B/.config" || { echo "   没开上：$key" >&2; missing=1; }
  done
  grep -q '^CONFIG_LOGO=y' "$B/.config" && { echo "   开机 logo 还开着" >&2; missing=1; }
  [ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }
  echo "   编译（-j$JOBS，Image）"
  make -s -C "$K" O="$B" ARCH=riscv -j"$JOBS" Image
  cp "$B/arch/riscv/boot/Image" "$OUT/Image"
  kernel_stamp "$OUT/Image" "$HERE" "$HERE/../../kernel-version.sh"
  rm -f "$OUT/k1-musepi-pro.dtb"
  echo "   Image $(du -h "$OUT/Image" | cut -f1)"
else
  echo "   已有 $OUT/Image，编它的文件没变"
fi

# ---- 设备树 ----
# 同一块板子上的机型共用内核，差别写在设备树里：机型目录里的 musepipro.dts 引用板子的 k1-musepi-pro.dts，再加自己的硬件。
# MACHINE 和 image/build.sh 的一样：image/machine/ 下的名字，或者一个目录（产品仓库里的机型，ADR 0047）。
MACHINE=${MACHINE:-musepi}
case "$MACHINE" in */*) MDTS=$MACHINE/musepipro.dts ;; *) MDTS=$HERE/../../machine/$MACHINE/musepipro.dts ;; esac
if [ -f "$MDTS" ]; then DTS_ID=$(sha256sum < "$MDTS" | cut -c1-16); else DTS_ID=board; fi
if [ ! -f "$OUT/k1-musepi-pro.dtb" ] || [ "$(cat "$OUT/.dtb-id" 2>/dev/null)" != "$DTS_ID" ]; then
  [ -f "$B/.config" ] || { echo "   内核的构建目录不在：删掉 $OUT/Image 重做" >&2; exit 1; }
  if [ -f "$MDTS" ]; then
    cp "$MDTS" "$K/arch/riscv/boot/dts/spacemit/qing-machine.dts"
    DTB=spacemit/qing-machine.dtb
  else
    DTB=$LINUX_DTB
  fi
  echo "   设备树 $DTB（机型 $MACHINE）"
  make -s -C "$K" O="$B" ARCH=riscv "$DTB"
  cp "$B/arch/riscv/boot/dts/$DTB" "$OUT/k1-musepi-pro.dtb"
  echo "$DTS_ID" > "$OUT/.dtb-id"
else
  echo "   已有 $OUT/k1-musepi-pro.dtb（机型 $MACHINE）"
fi

# ---- 固件（内核的 firmware loader 要的文件）：image/build.sh 把 <输出目录>/firmware 放进 initramfs 的 /lib/firmware ----
# Wi‑Fi 的驱动编在内核里，开机零点几秒就要固件，那时只有 initramfs。
echo "$FIRMWARE_FILES" | while read -r f sum; do
  [ -n "$f" ] || continue
  if [ "$(sha256sum "$OUT/firmware/$f" 2>/dev/null | cut -d' ' -f1)" != "$sum" ]; then
    echo "   固件 $f（linux-firmware $FIRMWARE_TAG）"
    mkdir -p "$(dirname "$OUT/firmware/$f")"
    curl -fsSL --retry 3 -o "$OUT/firmware/$f.part" "$FIRMWARE_URL/$FIRMWARE_TAG/$f"
    [ "$(sha256sum "$OUT/firmware/$f.part" | cut -d' ' -f1)" = "$sum" ] || { echo "   $f 的 sha256 不对" >&2; exit 1; }
    mv "$OUT/firmware/$f.part" "$OUT/firmware/$f"
  fi
done

# ---- OpenSBI ----
if [ ! -f "$OUT/fw_dynamic.itb" ]; then
  S=$SRC/opensbi
  checkout "$OPENSBI_GIT" "$OPENSBI_REV" "$S"
  echo "   OpenSBI（厂商的 k1_defconfig）"
  make -s -C "$S" PLATFORM=generic PLATFORM_DEFCONFIG=k1_defconfig -j"$JOBS" >/dev/null
  cp "$S/build/platform/generic/firmware/fw_dynamic.itb" "$OUT/fw_dynamic.itb"
else
  echo "   已有 $OUT/fw_dynamic.itb（删掉它就会重做）"
fi

# ---- U-Boot（FSBL 和 u-boot.itb 一起出） ----
if [ ! -f "$OUT/u-boot.itb" ] || [ ! -f "$OUT/FSBL.bin" ] || [ ! -f "$OUT/bootinfo_sd.bin" ]; then
  U=$SRC/uboot
  checkout "$UBOOT_GIT" "$UBOOT_REV" "$U"
  echo "   U-Boot（厂商的 k1_defconfig，打开 FAT 写）"
  # 厂商的 Makefile 把 FSBL.bin 这些写在源码树里，不认 O=：在源码树里编。
  make -s -C "$U" k1_defconfig >/dev/null
  # boot.scr 每次开机把两个槽的次数写回启动分区上的 uboot.env（fatwrite），qinit 起来后改回去（qbootenv）。
  "$U/scripts/config" --file "$U/.config" --enable FAT_WRITE --enable CMD_FAT
  make -s -C "$U" olddefconfig >/dev/null
  grep -q '^CONFIG_FAT_WRITE=y' "$U/.config" || { echo "   U-Boot 的 FAT_WRITE 没开上" >&2; exit 1; }
  make -s -C "$U" -j"$JOBS" >/dev/null
  cp "$U/FSBL.bin" "$U/u-boot.itb" "$U/bootinfo_sd.bin" "$OUT/"
  echo "   FSBL.bin $(du -h "$OUT/FSBL.bin" | cut -f1)，u-boot.itb $(du -h "$OUT/u-boot.itb" | cut -f1)"
else
  echo "   已有 u-boot.itb、FSBL.bin、bootinfo_sd.bin（删掉就会重做）"
fi
