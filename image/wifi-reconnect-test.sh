#!/usr/bin/env bash
# Wi‑Fi 掉线重连的验收（qnet::keep）：板子的镜像在 QEMU 里开机，两块模拟无线网卡，测试盘上的 hostapd 在 wlan1 当热点。
# 开发者模式进 shell 当「路由器」那头的人：
#   1. 开机热点连上了，可是没有 DHCP，只有链路本地地址：算没联上，擎自己隔一会儿重试。
#   2. shell 里给 wlan1 开 busybox 的 udhcpd（租约 60 秒）：擎下一次重试就拿到地址（「重连上了」），30 秒后续租（「续租了」）。
#   3. 杀掉 hostapd：擎看到「网断了」。再开 hostapd：擎自己连回去（第二次「网回来了」）。
#
#   image/wifi-reconnect-test.sh      # 要先 ARCH=arm64 image/docker/build.sh；约五分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
LOG=$OUT/wifi-reconnect.log
FIFO=$OUT/wifi-reconnect.fifo
STATE=$OUT/wifi-reconnect-state.img
# 状态盘：放上开发盘（shell 要它）。
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
rm -f "$STATE"; truncate -s 200M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$STATE"; rm -rf "$D"
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_DEV=1 QING_WIFI=qing-test ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null; }
wait_for() {  # 等串口上出现第 $2 次「$1」，最多 $3 秒
  for _ in $(seq "$3"); do
    [ "$(clean | grep -c -- "$1")" -ge "$2" ] && return 0
    sleep 1
  done
  return 1
}
sh_do() { printf '/sh\n' >&3; sleep 2; for c in "$@"; do printf '%s\n' "$c" >&3; sleep 1; done; printf 'exit\n' >&3; sleep 2; }
fail=
step() { if "$@"; then echo "  ok   ${*: -3:1}"; else echo "  FAIL ${*: -3:1}"; fail=1; fi; }
step wait_for "握手好了" 1 120
step wait_for "\[net\] 网断了" 1 60
# 两块网卡在同一台机器上：回包的源地址是本机 wlan1 的，内核默认当异常丢掉。真路由器是另一台机器，没这事；测试里放开。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local; echo 1 > /proc/sys/net/ipv4/conf/all/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/udhcpd.pid\noption subnet 255.255.255.0\noption lease 60\n' > /tmp/udhcpd.conf" \
      "touch /tmp/leases; udhcpd -f /tmp/udhcpd.conf &"   # 前台跑、放后台：日志打在串口上
step wait_for "\[net\] 重连上了" 1 200
# 租约 60 秒：过半（30 秒）就续。
step wait_for "\[net\] 续租了" 1 90
sh_do "killall hostapd"
step wait_for "\[net\] 网断了" 2 60
sh_do "/usr/share/qing/test/hostapd -B /usr/share/qing/test/hostapd.conf"
step wait_for "\[net\] 重连上了" 2 200
printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"
clean | grep -aE "\[net\]|网断了|网回来了|握手好了|联网" | head -20
if [ -z "$fail" ]; then echo "== 掉线以后自己连回来了"; else echo "== 有一步没过，看 $LOG"; exit 1; fi
