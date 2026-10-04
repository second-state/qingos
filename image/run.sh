#!/usr/bin/env bash
# 在 QEMU 里开机。串口就是你的终端：打字说话，/a /b /c 按键，/quit 关机。
#
#   image/run.sh                 # 交互
#   image/run.sh < demo.txt      # 喂脚本（stdin 关了运行时就退出，init 就关机）
#
# 控制台：开机后浏览器打开 http://127.0.0.1:8080/（口令在串口上）。
#
# 退出 QEMU：/quit 关机即可；卡住了按 Ctrl-A 再按 X。

set -euo pipefail
cd "$(dirname "$0")/.."
OUT=image/out
ARCH=${ARCH:-x86_64}

case "$ARCH" in
  x86_64)  QEMU=qemu-system-x86_64;  MACHINE="-M q35" ; CONSOLE=ttyS0 ;;
  aarch64) QEMU=qemu-system-aarch64; MACHINE="-M virt" ; CONSOLE=ttyAMA0 ;;
  *) echo "不认识的 ARCH=$ARCH" >&2; exit 1 ;;
esac

if [ -e /dev/kvm ] && [ "$ARCH" = "$(uname -m)" ]; then
  MACHINE="$MACHINE -enable-kvm -cpu host"
elif [ "$ARCH" = x86_64 ]; then
  # 没有 KVM 时别给 AVX：TCG 模拟 AVX/AVX-512 慢到语音合成像死了一样；SSE4 的 Nehalem 正常。
  MACHINE="$MACHINE -cpu ${CPU:-Nehalem}"
else
  MACHINE="$MACHINE -cpu cortex-a53"
fi

EXTRA=()
# 数据盘：模型。
[ -f "$OUT/qing-data.squashfs" ] && EXTRA+=(-drive "file=$OUT/qing-data.squashfs,if=virtio,format=raw,readonly=on")
# 声卡：virtio-snd，播放写到 WAV 文件（QEMU 的 wav 后端只有播放）。
EXTRA+=(-device virtio-sound-pci,audiodev=snd0 -audiodev "wav,id=snd0,path=${QING_SAID:-$OUT/said.wav}")
# 第二个串口（虚拟机里 /dev/ttyS1）接 MCU：宿主机上是 unix socket，用 qing-mcu-sim --socket 连上去当 MCU。
# 第一个串口还是你的终端（-nographic 的默认），写明白免得被第二个顶掉。
EXTRA+=(-chardev "socket,id=mcu,path=${QING_MCU:-$OUT/mcu.sock},server=on,wait=off" -serial mon:stdio -serial chardev:mcu)
# 测试钩子：QING_MIC=/usr/share/qing/test/mic.wav 用数据盘上的文件当麦克风；
# QING_CAP_ENV="K=V K2=V2" 给每个能力进程加环境变量（smoke.sh 用它把天气、消息指到宿主机的假服务器）。
APPEND="console=$CONSOLE,115200 quiet loglevel=4 panic=5 init=/init${QING_MIC:+ qing.mic=$QING_MIC}"
for kv in ${QING_CAP_ENV:-}; do APPEND="$APPEND qing.cap_env=$kv"; done

# 用户态网络：QEMU 自带 DHCP（10.0.2.15）、网关 10.0.2.2（也就是宿主机）、DNS 10.0.2.3。
# 宿主机的 127.0.0.1:${QING_CONSOLE_PORT:-8080} 转到虚拟机的 80：浏览器开 http://127.0.0.1:8080/ 就是控制台。
exec $QEMU $MACHINE -m "${MEM:-1536M}" -smp 2 \
  -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:${QING_CONSOLE_PORT:-8080}-:80" \
  "${EXTRA[@]}" \
  -nographic -no-reboot \
  -kernel "$OUT/vmlinuz" \
  -initrd "$OUT/initramfs.cpio.gz" \
  -append "$APPEND" \
  "$@"
