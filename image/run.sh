#!/usr/bin/env bash
# 在 QEMU 里开机。串口就是你的终端：打字说话，/a /b /c 按键，/quit 关机。
#
#   image/run.sh                 # 交互
#   image/run.sh < demo.txt      # 喂脚本（stdin 关了运行时就退出，init 就关机）
#
# 退出 QEMU：/quit 关机即可；卡住了按 Ctrl-A 再按 X。

set -euo pipefail
cd "$(dirname "$0")/.."
OUT=image/out
ARCH=${ARCH:-x86_64}

case "$ARCH" in
  x86_64)  QEMU=qemu-system-x86_64;  MACHINE="-M q35 -cpu max" ; CONSOLE=ttyS0 ;;
  aarch64) QEMU=qemu-system-aarch64; MACHINE="-M virt -cpu cortex-a53" ; CONSOLE=ttyAMA0 ;;
  *) echo "不认识的 ARCH=$ARCH" >&2; exit 1 ;;
esac

if [ -e /dev/kvm ] && [ "$ARCH" = "$(uname -m)" ]; then
  MACHINE="$MACHINE -enable-kvm"
fi

# 用户态网络：QEMU 自带 DHCP（10.0.2.15）、网关 10.0.2.2（也就是宿主机）、DNS 10.0.2.3。
exec $QEMU $MACHINE -m 256M -smp 2 \
  -nic user,model=virtio-net-pci \
  -nographic -no-reboot \
  -kernel "$OUT/vmlinuz" \
  -initrd "$OUT/initramfs.cpio.gz" \
  -append "console=$CONSOLE,115200 quiet loglevel=3 panic=5 init=/init" \
  "$@"
