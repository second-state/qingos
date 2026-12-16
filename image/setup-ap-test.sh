#!/usr/bin/env bash
# 配网热点的验收（qnet::ap，docs/adr/0021）：参考机型 headless 的镜像在 QEMU 里开机，三块模拟无线网卡。
#   wlan0：擎。没配 Wi‑Fi，开配网热点「Qing」（口令 qing1234）。
#   wlan1：测试盘上的 hostapd，当家里的 Wi‑Fi（qing-test）。
#   wlan2：开发者模式的 shell 里起 wpa_supplicant，当手机。
# 要对上：
#   手机连上热点（四次握手是擎当热点那头）、什么名字都解析成 192.168.4.1、配网页列出 qing-test；
#   先交一个错口令：擎连不上，热点再开；手机自己连回来，交一个不合格的控制台口令被拒，再交对的（带控制台口令 4821）：
#   擎关热点、连上 qing-test、拿到地址，控制台认 4821。
# 存下的口令是密文（ADR 0083）：状态盘上先放明文的旧 wifi.key、wifi-known.json，开机加密写回。关机后在状态盘的镜像里
#   找新口令和两个旧口令，都找不到；两个文件以 qseal1:disk: 开头（QEMU 里读不到芯片编号）。
# 三块网卡在同一台机器上：手机访问配网页走的是本机回环，不过空中（握手过空中）。
# 开发盘是 Toybox（ADR 0072）：没有 DHCP 的客户端，手机用固定的 192.168.4.100；HTTP 用 nc 发，wget 不能加请求头。
#
#   MACHINE=headless ARCH=arm64 image/docker/build.sh   # 先出没屏的参考机型
#   image/setup-ap-test.sh                              # 约四分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^setup_ap *= *"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 没开配网热点：先 MACHINE=headless ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/setup-ap.log
FIFO=$OUT/setup-ap.fifo
STATE=$OUT/setup-ap-state.img
# 状态盘：放上开发盘（shell 要它），和升级以前存的明文口令。
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
printf 'old-key-password-88\n' > "$D/wifi.key"; printf '[["old-net","old-net-password-77"]]' > "$D/wifi-known.json"; chmod 600 "$D/wifi.key" "$D/wifi-known.json"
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
http() {  # 手机发一个 HTTP 请求：方法、地址、路径、请求头里的 Host、JSON 请求体（可以不给）
  sh_do "b='${5:-}'; printf '$1 $3 HTTP/1.0\\r\\nHost: $4\\r\\nContent-Type: application/json\\r\\nContent-Length: %s\\r\\n\\r\\n%s' \${#b} \"\$b\" | nc -q 3 -W 5 $2 80; echo"
}
post() {  # 手机在配网页上交一个 Wi‑Fi（第二个参数是控制台口令，可以不给）
  http POST 192.168.4.1 /api/setup 192.168.4.1 "{\"ssid\":\"qing-test\",\"psk\":\"$1\",\"code\":\"${2:-}\"}"
}

check "开机开了配网热点" wait_for "access point \"Qing\" is on" 1 180
# 手机：连热点。
sh_do "printf 'network={\n ssid=\"Qing\"\n psk=\"qing1234\"\n key_mgmt=WPA-PSK\n proto=RSN\n pairwise=CCMP\n}\n' > /tmp/w.conf" \
      "/usr/share/qing/test/wpa_supplicant -B -i wlan2 -c /tmp/w.conf"
check "手机连上热点（擎当热点那头握手）" wait_for "connected, keys installed" 1 60
sh_do "ip addr add 192.168.4.100/24 dev wlan2" \
      "host captive.apple.com 192.168.4.1"
http GET 192.168.4.1 /api/setup 192.168.4.1
http GET 192.168.4.1 /hotspot-detect.html captive.apple.com
check "DNS 什么名字都答 192.168.4.1" wait_for "captive.apple.com has address 192.168.4.1" 1 10
check "配网页列出附近的 qing-test" wait_for '"ssid":"qing-test"' 1 10
check "手机探的网址也给配网页" wait_for "<title>Wi‑Fi</title>" 1 10
# 家里的 Wi‑Fi 那头要有 DHCP（image/wifi-reconnect-test.sh 一样的办法）。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/all/accept_local; echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/dhcpd.pid\noption subnet 255.255.255.0\n' > /tmp/dhcpd.conf" \
      "touch /tmp/leases; dhcpd -f /tmp/dhcpd.conf &"
post wrong-password-1
check "错口令：交上去了" wait_for '"ok":true' 1 10
check "错口令：擎连不上" wait_for "\[ap\] cannot connect to qing-test" 1 120
check "错口令：热点再开" wait_for "access point \"Qing\" is on" 2 60
check "手机自己连回来" wait_for "connected, keys installed" 2 60
post qing-test-12345678 12
check "控制台口令只有两位：不收" wait_for "the console password must be 4 to 8 digits" 1 10
post qing-test-12345678 4821
check "对的口令：交上去了" wait_for '"ok":true' 2 10
check "热点关了" wait_for "\[ap\] the access point is off" 2 20
check "擎连上 qing-test、拿到地址" wait_for "online: wlan0 192.168.77" 1 90
http POST 127.0.0.1 /api/login 127.0.0.1 '{"code":"4821"}'
check "控制台认配网页上设的口令" wait_for '"ok":true' 3 10
check "开机把旧的明文口令加密了" wait_for "encrypted .*wifi-known.json" 1 1
printf '/quit\n' >&3; sleep 2
exec 3>&-
for _ in $(seq 60); do kill -0 $Q 2>/dev/null || break; sleep 1; done
sealed() { debugfs -R "cat /$1" "$STATE" 2>/dev/null | grep -q '^qseal1:disk:'; }
check "状态盘上的 wifi.key 是密文" sealed wifi.key
check "状态盘上的 wifi-known.json 是密文" sealed wifi-known.json
n=$(grep -a -c -e qing-test-12345678 -e old-net-password-77 -e old-key-password-88 "$STATE")
check "状态盘的镜像里找不到口令（${n} 处）" test "$n" = 0
clean | grep -aE "\[ap\]|\[wifi\]|online|udhcpc: lease" | head -30
if [ -z "$fail" ]; then echo "== 配网热点走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
