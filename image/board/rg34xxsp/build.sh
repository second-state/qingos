#!/usr/bin/env bash
# 板子 rg34xxsp（Anbernic RG 34XXSP）：内核、设备树、U-Boot（带 BL31）。
# 在 qing-build 容器里跑，BOARD=rg34xxsp ARCH=arm64 image/docker/build.sh 会调它（机型在 VibePlay 的仓库里，ADR 0047）。
#
#   image/board/rg34xxsp/build.sh <输出目录>
#
# 产物（<输出目录> 里）：
#   Image                      内核，两版面板和 Wi‑Fi 的固件编在里面
#   qing-rg34xx-sp.dtb         屏 v1 的设备树；qing-rg34xx-sp-v2.dtb 是屏 v2 的；
#                              *-lpddr3.dtb 是内存 LPDDR3 的（vdd-dram 1.2 V）
#   firmware.bin               开机固件：SPL + BL31 + U-Boot，两种内存都认。mk-sd.sh 切成 SPL 和 FIT，各写两份
#                              （qconsole::bootfw 的布局）。在线升级也带它，设备自己换
# 屏是哪一版、内存是哪种，到货才知道（docs/research/rg34xxsp-bringup-2026-11-10.md「查不到的」），两样都出。
# 下载的包和源码树放 image/out/rg34xxsp-src，第二次只增量。删掉 <输出目录>/Image 或 u-boot-*.bin 就重做那一样。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=versions.sh
. "$HERE/versions.sh"
# shellcheck source=../../kernel-inputs.sh
. "$HERE/../../kernel-inputs.sh"
OUT=$(realpath -m "${1:?输出目录}")
SRC=$(realpath -m "${RG_SRC:-$HERE/../../out/rg34xxsp-src}")
mkdir -p "$OUT" "$SRC/dl"
export CROSS_COMPILE=${CROSS_COMPILE:-aarch64-linux-gnu-}
JOBS=${JOBS:-$(nproc)}

# 下载到 $SRC/dl，有了就不再下。给了散列就对一下。
fetch() {
  local url=$1 dst=$2 sha=${3:-}
  if [ ! -s "$dst" ]; then
    mkdir -p "$(dirname "$dst")"
    curl -fsSL --retry 3 -o "$dst.part" "$url" || { echo "   下不来：$url" >&2; exit 1; }
    mv "$dst.part" "$dst"
  fi
  if [ -n "$sha" ] && ! echo "$sha  $dst" | sha256sum -c --quiet; then
    echo "   散列不对：$dst" >&2; exit 1
  fi
}

# 解包到 $2。先解到容器自己的 /tmp 再拷：GNU tar 用 root 解到 Mac 挂进来的目录时，符号链接的占位文件打不开。
# Mac 的盘不分大小写：内核里只差大小写的一对文件（netfilter 的 xt_DSCP.h 和 xt_dscp.h 这类）只留得下一个。
# 我们不编它们（UNO Q 那份 git clone 也是这样）。拷的时候只忍这一种错。
untar() {
  local t err; t=$(mktemp -d); err=$(mktemp)
  tar -xf "$1" -C "$t" --strip-components=1
  rm -rf "$2"; mkdir -p "$2"
  cp -a "$t/." "$2" 2>"$err" || true
  if grep -v "File exists" "$err" | grep -q .; then cat "$err" >&2; exit 1; fi
  [ -s "$err" ] && echo "     只差大小写、留不下的文件 $(wc -l < "$err") 个（不编它们）"
  rm -rf "$t" "$err"
}

# ---- 内核 ----
if ! kernel_fresh "$OUT/Image" "$HERE" "$HERE/../../kernel-version.sh"; then
  K=$SRC/linux-$LINUX_VERSION
  if [ ! -f "$K/.qing-patched" ]; then
    echo "   内核源码 linux-$LINUX_VERSION，打 ROCKNIX 的 H700 补丁"
    fetch "$LINUX_URL" "$SRC/dl/linux-$LINUX_VERSION.tar.xz" "$LINUX_SHA256"
    untar "$SRC/dl/linux-$LINUX_VERSION.tar.xz" "$K"
    for p in $LINUX_PATCHES; do
      fetch "$ROCKNIX_RAW/devices/H700/patches/linux/$p" "$SRC/dl/patches/$p"
      patch -d "$K" -p1 --batch --forward --quiet < "$SRC/dl/patches/$p" || { echo "   补丁打不上：$p" >&2; exit 1; }
      echo "     $p"
    done
    touch "$K/.qing-patched"
  fi
  for p in $LINUX_PATCHES_SUSPEND; do
    [ -f "$K/.qing-rk-$p" ] && continue
    fetch "$ROCKNIX_RAW/devices/H700/patches/linux/$p" "$SRC/dl/patches/$p"
    patch -d "$K" -p1 --batch --forward --quiet < "$SRC/dl/patches/$p" || { echo "   补丁打不上：$p" >&2; exit 1; }
    echo "     $p"
    touch "$K/.qing-rk-$p"
  done
  # 自己的补丁（linux-patches/）：每个打一次，记在源码树里。已经解开的源码树也会补上新加的。
  for p in "$HERE"/linux-patches/*.patch; do
    [ -f "$K/.qing-$(basename "$p")" ] && continue
    patch -d "$K" -p1 --batch --forward --quiet < "$p" || { echo "   补丁打不上：$(basename "$p")" >&2; exit 1; }
    echo "     $(basename "$p")"
    touch "$K/.qing-$(basename "$p")"
  done

  # 编进内核的固件：EXTRA_FIRMWARE_DIR 下照 request_firmware 的名字放。
  FW=$SRC/firmware
  for f in $PANEL_FW; do
    fetch "$ROCKNIX_RAW/packages/linux-firmware/kernel-firmware/extra-firmware/panels/${f//,/%2C}" "$FW/panels/$f"
  done
  fetch "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/$WIFI_FW?h=$LINUX_FIRMWARE_TAG" "$FW/$WIFI_FW"
  fetch "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/$BT_FW?h=$LINUX_FIRMWARE_TAG" "$FW/$BT_FW"
  fetch "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/$BT_CFG_SRC?h=$LINUX_FIRMWARE_TAG" "$FW/$BT_CFG"
  EXTRA="$WIFI_FW $BT_FW $BT_CFG"
  for f in $PANEL_FW; do EXTRA="$EXTRA panels/$f"; done

  B=$K/build
  echo "   配置：defconfig + board/rg34xxsp/kernel.config"
  make -s -C "$K" O="$B" ARCH=arm64 defconfig >/dev/null
  "$K/scripts/kconfig/merge_config.sh" -m -O "$B" "$B/.config" "$HERE/kernel.config" >/dev/null
  "$K/scripts/config" --file "$B/.config" --set-str EXTRA_FIRMWARE "$EXTRA" --set-str EXTRA_FIRMWARE_DIR "$FW"
  make -s -C "$K" O="$B" ARCH=arm64 olddefconfig >/dev/null
  missing=0
  for key in $(grep '^CONFIG_.*=y' "$HERE/kernel.config" | sed 's/=y//'); do
    grep -q "^$key=y" "$B/.config" || { echo "   没开上：$key" >&2; missing=1; }
  done
  grep -q '^CONFIG_DRM_SUN8I_DW_HDMI=y' "$B/.config" && { echo "   HDMI 还开着" >&2; missing=1; }
  grep -q '^CONFIG_LOGO=y' "$B/.config" && { echo "   开机 logo 还开着" >&2; missing=1; }
  grep -q '^CONFIG_BT_\(HIDP\|RFCOMM\|BNEP\)=[ym]' "$B/.config" && { echo "   蓝牙多编了对着空口的协议（ADR 0081）" >&2; missing=1; }
  grep -q '^CONFIG_RESET_GPIO=[ym]' "$B/.config" && { echo "   RESET_GPIO 还开着：Wi‑Fi 上不了电" >&2; missing=1; }
  [ "$missing" = 0 ] || { echo "   内核配置有依赖没满足，看上面" >&2; exit 1; }

  echo "   编译（-j$JOBS，Image 和主线的 rg35xx-sp 设备树）"
  make -s -C "$K" O="$B" ARCH=arm64 -j"$JOBS" Image allwinner/sun50i-h700-anbernic-rg35xx-sp.dtb
  # QingOS 自己的设备树：两版屏，每版再出一份内存 LPDDR3 的（-lpddr3，vdd-dram 1.2 V）。用内核自己的 dtc，包含路径和内核编设备树时一样。
  for dts in "$HERE"/*.dts; do for ddr in "" lpddr3; do
    name=$(basename "$dts" .dts)${ddr:+-$ddr}
    if cpp -nostdinc -I "$K/include" -I "$K/arch/arm64/boot/dts" -I "$K/arch/arm64/boot/dts/allwinner" -undef -D__DTS__ ${ddr:+-DQING_LPDDR3} -x assembler-with-cpp "$dts" \
      | "$B/scripts/dtc/dtc" -q -I dts -O dtb -i "$K/arch/arm64/boot/dts/allwinner" -o "$OUT/$name.dtb" - 2>"$OUT/$name.dtc.log"; then
      echo "   设备树：$name.dtb"; rm -f "$OUT/$name.dtc.log"
    else
      echo "   设备树 $name 没编出来：" >&2; head -5 "$OUT/$name.dtc.log" >&2; exit 1
    fi
  done; done
  cp "$B/arch/arm64/boot/Image" "$OUT/Image"
  kernel_stamp "$OUT/Image" "$HERE" "$HERE/../../kernel-version.sh"
  echo "   Image $(du -h "$OUT/Image" | cut -f1)"
else
  echo "   已有 $OUT/Image，编它的文件没变"
fi

# ---- BL31（TF-A）和 U-Boot ----
# 固件照这个脚本和 uboot-patches/、tfa-patches/、stub-patches/ 编：哪个变了就重编。只看「文件在不在」会用上旧的
#（12-16 出 1.0.27 时差一点把会卡死的那版 SPL 发出去）。
FW_INPUTS=("$HERE/build.sh" "$HERE/uboot-patches" "$HERE/tfa-patches" "$HERE/stub-patches")
if ! kernel_fresh "$OUT/firmware.bin" "${FW_INPUTS[@]}"; then
  U=$SRC/u-boot-$UBOOT_VERSION
  if [ ! -f "$U/.qing-patched" ]; then
    echo "   U-Boot $UBOOT_VERSION"
    fetch "$UBOOT_URL" "$SRC/dl/u-boot-$UBOOT_VERSION.tar.gz" "$UBOOT_SHA256"
    untar "$SRC/dl/u-boot-$UBOOT_VERSION.tar.gz" "$U"
    # ROCKNIX 的两样：LPDDR3 的配置；0001 改 LPDDR3 的 TPR6 取位，只走 LPDDR3 那条路。
    fetch "$ROCKNIX_RAW/devices/H700/packages/u-boot-DDR3/sources/configs/anbernic_rg35xx_h700_lpddr3_defconfig" "$U/configs/anbernic_rg35xx_h700_lpddr3_defconfig"
    fetch "$ROCKNIX_RAW/devices/H700/packages/u-boot-DDR4/patches/0001-Update-dram_sun50i_h616.c.patch" "$SRC/dl/u-boot-0001.patch"
    patch -d "$U" -p1 --batch --forward --quiet < "$SRC/dl/u-boot-0001.patch"
    touch "$U/.qing-patched"
  fi
  # 卡上放两份固件（qconsole::bootfw）：FIT 不跟在 SPL 后面，A 在 1 MiB，B 在 2 MiB。
  # 原版从备份位置（256 KiB）起的 SPL 到 FIT A 往后 248 KiB 处找 FIT，和 FIT A 撞：改成往后 1 MiB。
  if [ ! -f "$U/.qing-split" ]; then
    sed -i 's|^\t\t\tsector += 128 \* 2;$|\t\t\tsector += 2048 - (128 - 8) * 2;|' "$U/arch/arm/mach-sunxi/board.c"
    grep -q 'sector += 2048 - (128 - 8) \* 2;' "$U/arch/arm/mach-sunxi/board.c" || { echo "   U-Boot 的备份位置改不上：这一版的 board.c 变了" >&2; exit 1; }
    touch "$U/.qing-split"
  fi
  # LPDDR4 也用 ROCKNIX 的配置。主线的 anbernic_rg35xx_h700_defconfig 编出来的在真机上走不到 U-Boot
  #（12-15 在一台 LPDDR4、屏 v1 的机器上试的；内存参数两份一样，差在 EFI 和上电的几项）。
  # ROCKNIX 的还让 U-Boot 一起来就点灯：灯亮了就是过了内存初始化。
  [ -f "$U/configs/anbernic_rg35xx_h700_lpddr4_defconfig" ] || fetch "$ROCKNIX_RAW/devices/H700/packages/u-boot-DDR4/sources/configs/anbernic_rg35xx_h700_lpddr4_defconfig" "$U/configs/anbernic_rg35xx_h700_lpddr4_defconfig"
  # 一份固件认两种内存（uboot-patches/0001）：SPL 先照 LPDDR4 试，不成再照 LPDDR3 试。
  # 厂家两种内存都用，外观看不出来；12-15 见过 LPDDR3 配屏 v2、LPDDR4 配屏 v1。
  # 源码树上记着打的是哪一版补丁。补丁改了，树还是旧的：不猜，删掉树重来。
  PATCHES=$(cat "$HERE"/uboot-patches/*.patch | sha256sum | cut -c1-16)
  if [ ! -f "$U/.qing-dram-auto" ]; then
    for p in "$HERE"/uboot-patches/*.patch; do
      patch -d "$U" -p1 --batch --forward --quiet < "$p" || { echo "   U-Boot 的补丁打不上：$p" >&2; exit 1; }
    done
    echo "$PATCHES" > "$U/.qing-dram-auto"
  elif [ "$(cat "$U/.qing-dram-auto")" != "$PATCHES" ]; then
    echo "   uboot-patches/ 改过了，$U 还是照旧补丁打的：删掉这个目录再来" >&2; exit 1
  fi
  # BL31 带休眠（PSCI SYSTEM_SUSPEND）。休眠那段代码用 U-Boot 的内存驱动和配置编，所以 U-Boot 的源码要先在。
  # 源码树另起一个名字：原版那份（没打补丁）可能还在缓存里。
  # tfa-patches/ 和 stub-patches/（断电睡）和 uboot-patches/ 一样：树上记着打的是哪一版，改了就删掉树重来。
  T=$SRC/tf-a-$TFA_VERSION-suspend
  STUB=$SRC/h700-suspend-stub
  OWN=$(cat "$HERE"/uboot-patches/*.patch "$HERE"/tfa-patches/*.patch "$HERE"/stub-patches/*.patch | sha256sum | cut -c1-16)
  for d in "$T" "$STUB"; do
    [ ! -d "$d" ] || [ "$(cat "$d/.qing-own" 2>/dev/null)" = "$OWN" ] || { echo "   tfa-patches/ 或 stub-patches/ 改过了，$d 还是旧的：删掉这个目录再来" >&2; exit 1; }
  done
  if [ ! -f "$T/.qing-patched" ]; then
    rm -rf "$T"
    git clone -q --depth 1 --branch "$TFA_VERSION" "$TFA_GIT" "$T"
    # ROCKNIX 还有一个 000-use-gcc-for-asm：它的构建环境要的。这里原版就编得过，打了反而找不到编译器。
    for p in 001-allwinner-h616-psci-system-suspend.patch; do
      fetch "$ROCKNIX_RAW/packages/tools/atf/patches/H700/$p" "$SRC/dl/tfa-$p"
      patch -d "$T" -p1 --batch --forward --quiet < "$SRC/dl/tfa-$p" || { echo "   TF-A 的补丁打不上：$p" >&2; exit 1; }
    done
    for p in "$HERE"/tfa-patches/*.patch; do
      patch -d "$T" -p1 --batch --forward --quiet < "$p" || { echo "   TF-A 的补丁打不上：$p" >&2; exit 1; }
    done
    echo "$OWN" > "$T/.qing-own"
    touch "$T/.qing-patched"
  fi
  if [ ! -f "$STUB/suspend_stub_lpddr4.bin" ] || [ ! -f "$STUB/suspend_stub_lpddr3.bin" ]; then
    fetch "$SUSPEND_STUB_URL" "$SRC/dl/h700-suspend-stub.tar.gz" "$SUSPEND_STUB_SHA256"
    untar "$SRC/dl/h700-suspend-stub.tar.gz" "$STUB"
    for p in "$HERE"/stub-patches/*.patch; do
      patch -d "$STUB" -p1 --batch --forward --quiet < "$p" || { echo "   休眠那段代码的补丁打不上：$p" >&2; exit 1; }
    done
    echo "$OWN" > "$STUB/.qing-own"
    for ddr in lpddr4 lpddr3; do
      cfg=anbernic_rg35xx_h700_lpddr4_defconfig
      [ "$ddr" = lpddr3 ] && cfg=anbernic_rg35xx_h700_lpddr3_defconfig
      mkdir -p "$STUB/build-$ddr"
      make -s -C "$STUB/build-$ddr" -f "$STUB/Makefile" SRC_DIR="$STUB" UBOOT_DIR="$U" ATF_DIR="$T" DEFCONFIG="$U/configs/$cfg" OUT="suspend_stub_$ddr.bin" >/dev/null
      echo "   休眠的那段代码（$ddr）$(stat -c %s "$STUB/suspend_stub_$ddr.bin") 字节"
    done
  fi
  BL31=$T/build/sun50i_h616/release/bl31.bin
  if [ ! -f "$BL31" ]; then
    echo "   BL31：TF-A $TFA_VERSION，PLAT=sun50i_h616，带休眠"
    make -s -C "$T" PLAT=sun50i_h616 DEBUG=0 -j"$JOBS" SUNXI_SYSTEM_SUSPEND=1 SUNXI_SUSPEND_STUB="$STUB/suspend_stub_lpddr4.bin" SUNXI_SUSPEND_STUB2="$STUB/suspend_stub_lpddr3.bin" bl31 >/dev/null
  fi

  # 用 ROCKNIX 的 LPDDR4 配置，加上「两种内存都试」。不等开机菜单。
  UB=$U/build-auto
  make -s -C "$U" O="$UB" anbernic_rg35xx_h700_lpddr4_defconfig >/dev/null
  "$U/scripts/config" --file "$UB/.config" --set-val BOOTDELAY 0 --enable QING_DRAM_AUTO
  # FIT A 在 1 MiB（0x7f0 + 16 个扇区）。版本串带 qing-split：设备靠它认新布局的 SPL，没带的不写。
  "$U/scripts/config" --file "$UB/.config" --set-val SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR 0x7f0 --set-str LOCALVERSION "-qing-split"
  make -s -C "$U" O="$UB" olddefconfig >/dev/null
  grep -q "^CONFIG_QING_DRAM_AUTO=y" "$UB/.config" || { echo "   QING_DRAM_AUTO 没开上" >&2; exit 1; }
  # H616 没有 SCP（crust），给一个空的，binman 就不找了。
  make -s -C "$U" O="$UB" -j"$JOBS" BL31="$BL31" SCP=/dev/null >/dev/null
  grep -q "qing-split" "$UB/spl/sunxi-spl.bin" || { echo "   SPL 里没有 qing-split：设备不会认这份固件" >&2; exit 1; }
  cp "$UB/u-boot-sunxi-with-spl.bin" "$OUT/firmware.bin"
  kernel_stamp "$OUT/firmware.bin" "${FW_INPUTS[@]}"
  rm -f "$OUT"/u-boot-lpddr*.bin "$OUT"/firmware-lpddr*.bin   # 以前分两种内存各一份，别再写到卡上
  echo "   开机固件 $(du -h "$OUT/firmware.bin" | cut -f1)"
else
  echo "   已有 firmware.bin，编它的文件没变"
fi
