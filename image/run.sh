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
ARCH=${ARCH:-x86_64}
[ "$ARCH" = arm64 ] && ARCH=aarch64

case "$ARCH" in
  x86_64)  QEMU=qemu-system-x86_64;  MACHINE="-M q35" ; CONSOLE=ttyS0;   OUT=${QING_OUT:-image/out};      KERNEL=$OUT/vmlinuz ;;
  # 板子的镜像（ARCH=arm64 image/build.sh 做的）先在 virt 机型里跑：同一个内核、同一个 initramfs。
  # QING_KERNEL=image/out/rg34xxsp/Image：换成游戏机板子的内核，用户态不变（到货前先在 QEMU 里验这个内核）。
  aarch64) QEMU=qemu-system-aarch64; MACHINE="-M virt" ; CONSOLE=ttyAMA0; OUT=${QING_OUT:-image/out/unoq}; KERNEL=${QING_KERNEL:-$OUT/Image} ;;
  # 板子 MUSE Pi Pro 的镜像（ARCH=riscv64 image/build.sh 做的）也先在 virt 里跑：同一个内核、同一个 initramfs。
  # 固件用 QEMU 自带的 OpenSBI。riscv64 只能纯模拟，比 arm64 慢得多。
  riscv64) QEMU=qemu-system-riscv64; MACHINE="-M virt" ; CONSOLE=ttyS0;   OUT=${QING_OUT:-image/out/musepipro}; KERNEL=${QING_KERNEL:-$OUT/Image} ;;
  # 32 位 ARM（ARCH=armv7 image/build.sh 做的）：没有板子，只在 virt 里跑。highmem=off：内核没开 LPAE，PCI 要放在 4 GB 以下。
  armv7)   QEMU=qemu-system-arm;     MACHINE="-M virt,highmem=off" ; CONSOLE=ttyAMA0; OUT=${QING_OUT:-image/out/armv7}; KERNEL=${QING_KERNEL:-$OUT/zImage} ;;
  *) echo "不认识的 ARCH=$ARCH" >&2; exit 1 ;;
esac

if [ -e /dev/kvm ] && [ "$ARCH" = "$(uname -m)" ]; then
  MACHINE="$MACHINE -enable-kvm -cpu host"
elif [ "$(uname -s)" = Darwin ] && [ "$ARCH" = aarch64 ] && [ "$(uname -m)" = arm64 ]; then
  # Apple 芯片的 Mac 跑板子的 arm64 镜像：HVF 加速，比 x86 的纯模拟快几十倍。
  MACHINE="$MACHINE -accel hvf -cpu host"
elif [ "$ARCH" = x86_64 ]; then
  # 没有 KVM 时别给 AVX：TCG 模拟 AVX/AVX-512 慢到语音合成像死了一样；SSE4 的 Nehalem 正常。
  MACHINE="$MACHINE -cpu ${CPU:-Nehalem}"
elif [ "$ARCH" = riscv64 ]; then
  # 照板子的 X60 核给扩展：RVV 1.0（VLEN 256）、Zba、Zbb、Zbs。app 的本机码按这几样编（crates/qmcp/src/bin/compile.rs），
  # 没有 V 的 CPU 装不了。不用 max：QEMU 8.2 的 max 加 7.3 的内核在这里开不了机，串口上没有内核的字（2026-11-20）。
  MACHINE="$MACHINE -cpu ${CPU:-rv64,v=true,vlen=256,zba=true,zbb=true,zbs=true}"
elif [ "$ARCH" = armv7 ]; then
  # virt 上的 32 位核只有 A7 和 A15。A7 和老设备上的 A8、A9 是同一档（ARMv7-A，有 NEON）。
  MACHINE="$MACHINE -cpu ${CPU:-cortex-a7}"
else
  # max：全部指令集都给（板子是 A53，没有 dotprod/fp16 这些；要验板子那档用 CPU=cortex-a53）。
  MACHINE="$MACHINE -cpu ${CPU:-max}"
fi

EXTRA=()
# 数据盘：模型（只读）。状态盘：授权、设置、key（可写，重启还在）。
[ -f "$OUT/qing-data.squashfs" ] && EXTRA+=(-drive "file=$OUT/qing-data.squashfs,if=virtio,format=raw,readonly=on")
[ -f "$OUT/qing-state.img" ] && EXTRA+=(-drive "file=${QING_STATE:-$OUT/qing-state.img},if=virtio,format=raw")
# 启动分区的替身（FAT）：验“这次启动算成功”和升级。
SLOT=""
[ -f "$OUT/qing-esp.img" ] && EXTRA+=(-drive "file=${QING_ESP:-$OUT/qing-esp.img},if=virtio,format=raw") && SLOT=" qing.slot=a"
# 插着的卡：QING_CARD=<FAT 盘的文件>（image/game-test.sh 验从卡上装 app）。
[ -n "${QING_CARD:-}" ] && EXTRA+=(-drive "file=$QING_CARD,if=virtio,format=raw,readonly=on")
# 声卡：virtio-snd，播放写到 WAV 文件（QEMU 的 wav 后端只有播放）。
EXTRA+=(-device virtio-sound-pci,audiodev=snd0 -audiodev "wav,id=snd0,path=${QING_SAID:-$OUT/said.wav}")
# 小屏：virtio-gpu。没有窗口（-nographic），用 QEMU 的监视器截图看：
#   echo screendump x.ppm | python3 image/monitor.py
# 分辨率：默认按 8 寸屏 1280×800（QING_SCREEN=宽x高 可以换）。
RES=${QING_SCREEN:-1280x800}
EXTRA+=(-vga none -device "virtio-gpu-pci,xres=${RES%x*},yres=${RES#*x}" -monitor "unix:${QING_MONITOR:-$OUT/monitor.sock},server=on,wait=off")
# 触摸：virtio-tablet 是绝对坐标的指针，用户态当触摸屏读（evdev）。监视器里 mouse_move/mouse_button 能模拟点一下。
# 看门狗：qinit 停喂 30 秒就重启虚拟机（和板子上的硬件看门狗一样）。
EXTRA+=(-device i6300esb -action watchdog=reset)
# 开机时钟从哪起：QING_RTC=1970-01-01T00:00:00 模拟板子断电后（RTC 写不进，从 1970 年走起），验对时以前不发走表。
[ -n "${QING_RTC:-}" ] && EXTRA+=(-rtc "base=$QING_RTC")
# 键盘：游戏键（ADR 0030）。监视器里 sendkey right 1000 按住右键一秒（image/game-test.sh）。
EXTRA+=(-device virtio-keyboard-pci)
# QING_TOUCH=0 不接 virtio-tablet：机型 game 的真机没有触摸（image/game-test.sh）。
[ "${QING_TOUCH:-1}" = 0 ] || EXTRA+=(-device virtio-tablet-pci)
EXTRA+=(-qmp "unix:${QING_QMP:-$OUT/qmp.sock},server=on,wait=off")
# MCU 那条线：宿主机上是 unix socket，用 qmcu-sim --socket 连上去当 MCU。
EXTRA+=(-chardev "socket,id=mcu,path=${QING_MCU:-$OUT/mcu.sock},server=on,wait=off")
BRIDGE=""
if [ "$ARCH" = x86_64 ]; then
  # q35 有两个串口：第一个还是你的终端（写明白免得被第二个顶掉），第二个（/dev/ttyS1）接 MCU。
  EXTRA+=(-serial mon:stdio -serial chardev:mcu)
else
  # virt 只有一个 PL011，MCU 走 virtio 串口（/dev/hvc0）；内核命令行告诉运行时桥在哪。
  EXTRA+=(-device virtio-serial-pci -device virtconsole,chardev=mcu)
  BRIDGE=" qing.bridge=/dev/hvc0"
fi
# 测试钩子：QING_MIC=/usr/share/qing/test/mic.wav 用数据盘上的文件当麦克风；
# QING_CAP_ENV="K=V K2=V2" 给每个能力进程加环境变量（smoke.sh 用它把天气、消息指到宿主机的假服务器）。
# 走二进制帧的 MCU（小黄鸭）：QING_MCU_FRAMES=1 把这条线给它，不给文字的桥（vibeduck 仓库的 machine/qemu-test.sh）。
if [ -n "${QING_MCU_FRAMES:-}" ]; then
  if [ "$ARCH" = x86_64 ]; then BRIDGE=" qing.mcu=/dev/ttyS1"; else BRIDGE=" qing.mcu=/dev/hvc0"; fi
fi
APPEND="console=$CONSOLE,115200 quiet loglevel=4 panic=5 init=/init${QING_MIC:+ qing.mic=$QING_MIC}$BRIDGE$SLOT"
for kv in ${QING_CAP_ENV:-}; do APPEND="$APPEND qing.cap_env=$kv"; done
[ -n "${QING_SCREEN_DEBUG:-}" ] && APPEND="$APPEND qing.screen_debug"
# 竖面板横着用：QING_ROTATE=90 QING_SCREEN=800x1280（面板是竖的，画面转过来）。
[ -n "${QING_ROTATE:-}" ] && APPEND="$APPEND qing.rotate=$QING_ROTATE"
# 试装（板子上 install.sh --try）：不记启动成功，日志抄到启动分区的 qing/trial.log。
[ -n "${QING_TRIAL:-}" ] && APPEND="$APPEND qing.trial"
# 开发者模式（docs/adr/0010）：串口上 /sh 进开发盘里的 shell。开发盘 qing-dev.squashfs 要在状态盘上。
[ -n "${QING_DEV:-}" ] && APPEND="$APPEND qing.dev=1"
# 内核命令行上再加几项：QING_APPEND="lsm=lockdown"（image/workspace-test.sh 用它关掉 Landlock，验隔离做不成就不跑）。
[ -n "${QING_APPEND:-}" ] && APPEND="$APPEND $QING_APPEND"
# 看门狗验收：开机这么多秒后 qinit 停喂（image/watchdog-test.sh）。
[ -n "${QING_WATCHDOG_STOP:-}" ] && APPEND="$APPEND qing.watchdog_stop=$QING_WATCHDOG_STOP"
# 运行时卡死的验收：心跳多少秒不变算卡住（默认 60，image/hang-test.sh 用 15）。
[ -n "${QING_HANG_SECS:-}" ] && APPEND="$APPEND qing.hang_secs=$QING_HANG_SECS"
# Wi‑Fi 握手的验收（image/wifi-test.sh）：模拟网卡两块，测试盘上的 hostapd 当热点，擎连它。
[ -n "${QING_WIFI:-}" ] && APPEND="$APPEND mac80211_hwsim.radios=2 qing.wifi=$QING_WIFI qing.wifi_psk=${QING_WIFI_PSK:-qing-test-12345678} qing.exec=/usr/share/qing/test/hostapd,-B,/usr/share/qing/test/hostapd.conf"
# 卡上配 Wi‑Fi 的验收（image/card-wifi-test.sh）：模拟网卡两块，hostapd 在 wlan1 当热点，不给擎配 Wi‑Fi，口令从卡上来。
[ -n "${QING_HOTSPOT:-}" ] && APPEND="$APPEND mac80211_hwsim.radios=2 qing.exec=/usr/share/qing/test/hostapd,-B,/usr/share/qing/test/hostapd.conf"
# 配网热点的验收（image/setup-ap-test.sh）：模拟网卡三块，擎在 wlan0 开配网热点，hostapd 在 wlan1 当家里的 Wi‑Fi，
# wlan2 留给开发者模式 shell 里的 wpa_supplicant 当手机。不给擎配 Wi‑Fi。
[ -n "${QING_SETUP_AP:-}" ] && APPEND="$APPEND mac80211_hwsim.radios=3 qing.exec=/usr/share/qing/test/hostapd,-B,/usr/share/qing/test/hostapd.conf"

# 用户态网络：QEMU 自带 DHCP（10.0.2.15）、网关 10.0.2.2（也就是宿主机）、DNS 10.0.2.3。
# romfile= 是不要网卡的 PXE ROM（我们不从网络启动；runner 上 aarch64 找不到 efi-virtio.rom 会直接起不来）。
# 宿主机的 127.0.0.1:${QING_CONSOLE_PORT:-8080} 转到虚拟机的 80：浏览器开 http://127.0.0.1:8080/ 就是控制台。
# 手机要进来：QING_CONSOLE_BIND=0.0.0.0，手机开 http://<Mac 的局域网地址>:8080/。
# 开窗口：QING_DISPLAY=cocoa（Mac）或 gtk（Linux）。屏显示在窗口里，鼠标点就是触摸；串口还在这个终端。
# 再转几个端口：QING_FWD="tcp:127.0.0.1:7342-:7342 tcp:127.0.0.1:9000-:9000"，空格隔开（image/listen-test.sh 验 app 等连）。
NET="user,id=net0,hostfwd=tcp:${QING_CONSOLE_BIND:-127.0.0.1}:${QING_CONSOLE_PORT:-8080}-:80"
for f in ${QING_FWD:-}; do NET="$NET,hostfwd=$f"; done
if [ -n "${QING_DISPLAY:-}" ]; then
  GFX=(-display "$QING_DISPLAY")
else
  GFX=(-nographic)
fi
exec $QEMU $MACHINE -m "${MEM:-1536M}" -smp 2 \
  -netdev "$NET" -device virtio-net-pci,netdev=net0,romfile= \
  "${EXTRA[@]}" \
  "${GFX[@]}" -no-reboot \
  -kernel "$KERNEL" \
  -initrd "$OUT/initramfs.cpio.gz" \
  -append "$APPEND" \
  "$@"
