#!/usr/bin/env bash
# 参考机型 handheld 从卡上配 Wi‑Fi 的验收：卡根目录上一个 wifi.toml（ssid、password 两行），插卡开机就连。
# 模拟网卡两块，测试盘上的 hostapd 在 wlan1 当热点（qing-test），不给擎配 Wi‑Fi，口令只从卡上来。
#   第一次开机：读卡上的文件，握手连上。热点那头开 DHCP（开发者模式的 shell 里起 udhcpd），拿到地址才存下名字、口令和文件的指纹。
#   第二次开机（同一张卡、同一个状态盘）：同一份文件不再用，照存下的连上。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/card-wifi-test.sh                                          # 约五分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^wifi *= *"wifi.toml"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
command -v mcopy >/dev/null || { echo "要 mtools：brew install mtools"; exit 1; }
LOG=$OUT/card-wifi.log
STATE=$OUT/card-wifi-state.img
CARD=$OUT/card-wifi-card.img
FIFO=$OUT/card-wifi.fifo
WORK=$(mktemp -d)

printf 'ssid = "qing-test"\npassword = "qing-test-12345678"\n' > "$WORK/wifi.toml"
rm -f "$CARD"; truncate -s 32M "$CARD"; mformat -i "$CARD" -F :: && mcopy -i "$CARD" "$WORK/wifi.toml" :: || exit 1
# 状态盘：放上开发盘（shell 要它）。
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$STATE"; rm -rf "$D"
trap 'rm -rf "$FIFO" "$STATE" "$CARD" "$WORK"' EXIT

fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
boot() {  # 开一次机，等到能说话
  rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
  ( QING_DEV=1 QING_HOTSPOT=1 QING_CARD=$CARD QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  wait_for "它在等你说话" 150
}
sh_do() { printf '/sh\n' >&3; sleep 2; for c in "$@"; do printf '%s\n' "$c" >&3; sleep 1; done; printf 'exit\n' >&3; sleep 2; }
halt() { printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-; }

echo "== 第一次开机：用卡上的 wifi.toml"
check "开机" boot
check "读到卡上的文件" wait_for "卡上的 wifi.toml：连 qing-test" 1
check "握手连上热点" wait_for "握手好了" 1
check "没拿到地址先不存" test -z "$(clean | grep '存下了')"
# 和 image/wifi-reconnect-test.sh 一样：热点那头开 DHCP，擎下一次重试拿到地址。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local; echo 1 > /proc/sys/net/ipv4/conf/all/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/udhcpd.pid\noption subnet 255.255.255.0\n' > /tmp/udhcpd.conf" \
      "touch /tmp/leases; udhcpd -f /tmp/udhcpd.conf &"
check "拿到地址以后存下了" wait_for "用卡上的文件连上了 qing-test，存下了" 240
! clean | grep -q "qing-test-12345678"; check "口令没进日志" test $? -eq 0
cp "$LOG" "$OUT/card-wifi-1.log"
halt

echo "== 第二次开机：同一份文件不再用，照存下的连"
check "开机" boot
! clean | grep -q "卡上的 wifi.toml：连"; check "没再用卡上的文件" test $? -eq 0
check "照存下的连上热点" wait_for "握手好了" 1
halt

if [ -z "$fail" ]; then echo "== 卡上配 Wi‑Fi 全过"; else echo "== 有没过的，看 $LOG 和 $OUT/card-wifi-1.log"; exit 1; fi
