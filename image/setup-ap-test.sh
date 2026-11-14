#!/usr/bin/env bash
# 配网热点的验收（qnet::ap，docs/adr/0021）：小黄鸭的镜像在 QEMU 里开机，三块模拟无线网卡。
#   wlan0：擎。没配 Wi‑Fi，开配网热点「VibeDuck」（口令 qing1234）。
#   wlan1：测试盘上的 hostapd，当家里的 Wi‑Fi（qing-test）。
#   wlan2：开发者模式的 shell 里起 wpa_supplicant，当手机。
# 要对上：
#   手机连上热点（四次握手是擎当热点那头）、DHCP 拿到 192.168.4.100、什么名字都解析成 192.168.4.1、配网页列出 qing-test；
#   先交一个错口令：擎连不上，热点再开；手机自己连回来，交一个不合格的控制台口令被拒，再交对的（带控制台口令 4821）：
#   擎关热点、连上 qing-test、拿到地址，控制台认 4821。
# 三块网卡在同一台机器上：手机访问配网页走的是本机回环，不过空中（DHCP 和握手过空中）。
#
#   MACHINE=vibeduck ARCH=arm64 image/docker/build.sh   # 先出鸭子的镜像
#   image/setup-ap-test.sh                              # 约四分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^setup_ap *= *"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 没开配网热点：先 MACHINE=vibeduck ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/setup-ap.log
FIFO=$OUT/setup-ap.fifo
STATE=$OUT/setup-ap-state.img
# 状态盘：放上开发盘（shell 要它）。
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
rm -f "$STATE"; truncate -s 200M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$STATE"; rm -rf "$D"
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock" "$OUT/mcu.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_DEV=1 QING_SETUP_AP=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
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
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
post() {  # 手机在配网页上交一个 Wi‑Fi（第二个参数是控制台口令，可以不给）
  sh_do "wget -q -O - --header 'Content-Type: application/json' --post-data '{\"ssid\":\"qing-test\",\"psk\":\"$1\",\"code\":\"${2:-}\"}' http://192.168.4.1/api/setup; echo"
}

check "开机开了配网热点" wait_for "热点「VibeDuck」开了" 1 180
# 手机：连热点。
sh_do "printf 'network={\n ssid=\"VibeDuck\"\n psk=\"qing1234\"\n key_mgmt=WPA-PSK\n proto=RSN\n pairwise=CCMP\n}\n' > /tmp/w.conf" \
      "/usr/share/qing/test/wpa_supplicant -B -i wlan2 -c /tmp/w.conf"
check "手机连上热点（擎当热点那头握手）" wait_for "连上来了，钥匙装好了" 1 60
sh_do "udhcpc -i wlan2 -n -q -s /bin/true" \
      "nslookup captive.apple.com 192.168.4.1" \
      "wget -q -O - http://192.168.4.1/api/setup; echo" \
      "wget -q -O - --header 'Host: captive.apple.com' http://192.168.4.1/hotspot-detect.html | grep title"
check "DHCP 发了 192.168.4.100" wait_for "lease of 192.168.4.100 obtained from 192.168.4.1" 1 10
check "DNS 什么名字都答 192.168.4.1" wait_for "Address.*192.168.4.1" 1 10
check "配网页列出附近的 qing-test" wait_for '"ssid":"qing-test"' 1 10
check "手机探的网址也给配网页" wait_for "<title>连 Wi‑Fi</title>" 1 10
# 家里的 Wi‑Fi 那头要有 DHCP（image/wifi-reconnect-test.sh 一样的办法）。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/all/accept_local; echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/udhcpd.pid\noption subnet 255.255.255.0\n' > /tmp/udhcpd.conf" \
      "touch /tmp/leases; udhcpd -f /tmp/udhcpd.conf &"
post wrong-password-1
check "错口令：交上去了" wait_for '"ok":true' 1 10
check "错口令：擎连不上" wait_for "\[ap\] 连不上 qing-test" 1 120
check "错口令：热点再开" wait_for "热点「VibeDuck」开了" 2 60
check "手机自己连回来" wait_for "连上来了，钥匙装好了" 2 60
post qing-test-12345678 12
check "控制台口令只有两位：不收" wait_for "returned error" 1 10
post qing-test-12345678 4821
check "对的口令：交上去了" wait_for '"ok":true' 2 10
check "热点关了" wait_for "\[ap\] 热点关了" 2 20
check "擎连上 qing-test、拿到地址" wait_for "联网：wlan0 192.168.77" 1 90
sh_do "wget -q -O - --header 'Content-Type: application/json' --post-data '{\"code\":\"4821\"}' http://127.0.0.1/api/login; echo"
check "控制台认配网页上设的口令" wait_for '"ok":true' 3 10
printf '/quit\n' >&3; sleep 2
clean | grep -aE "\[ap\]|\[wifi\]|联网|udhcpc: lease" | head -30
if [ -z "$fail" ]; then echo "== 配网热点走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
