#!/bin/sh
# 开一次机：U-Boot 走 distro boot 找到 boot.scr，booti 起假内核失败后 reset，-no-reboot 让 QEMU 退出。
# 用法：boot1.sh <disk.img> <u-boot.bin> <log>
T=timeout; command -v gtimeout >/dev/null && T=gtimeout
exec $T 90 qemu-system-aarch64 -M virt,highmem=off -cpu cortex-a57 -m 1G -nographic -no-reboot \
  -bios "$2" -drive if=none,file="$1",format=raw,id=d -device ahci,id=ahci -device ide-hd,drive=d,bus=ahci.0 \
  -nic none </dev/null >"$3" 2>&1
