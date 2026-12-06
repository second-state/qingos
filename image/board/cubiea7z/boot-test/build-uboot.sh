#!/bin/sh
# 编一个和厂商同版本的 U-Boot（v2018.07 的 qemu_arm64），打开 setexpr、env import/export、FAT、SCSI 读写。
# 在容器里跑（run-tests.sh 会调）：/w 是这个目录，/w/out 放 u-boot.bin。ENV_SIZE=0x20000 编一个 128 KiB 环境的。
set -e
cd /tmp
[ -d u-boot-2018.07 ] || { curl -fsSL https://ftp.denx.de/pub/u-boot/u-boot-2018.07.tar.bz2 | tar xj; }
cd u-boot-2018.07
[ -n "$ENV_SIZE" ] && sed -i "s/#define CONFIG_ENV_SIZE.*/#define CONFIG_ENV_SIZE $ENV_SIZE/" include/configs/qemu-arm.h
make O=/tmp/build qemu_arm64_defconfig >/dev/null
cd /tmp/build
for c in FAT_WRITE CMD_SETEXPR CMD_IMPORTENV CMD_EXPORTENV CMD_FAT CMD_FS_GENERIC; do sed -i "/CONFIG_$c[= ]/d" .config; echo "CONFIG_$c=y" >> .config; done
make olddefconfig >/dev/null
make -j8 >/tmp/build.log 2>&1 || { tail -30 /tmp/build.log; exit 1; }
mkdir -p "/w/out$ENV_SIZE" && cp u-boot.bin "/w/out$ENV_SIZE/"
