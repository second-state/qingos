#!/usr/bin/env bash
# 没有密码的 Wi‑Fi（ADR 0086）在 QEMU 里的验收，照酒店里的样子走一遍：
#   内核的模拟无线网卡三块，测试盘上的 hostapd 在 wlan1 开一个没有密码的热点 Hotel-Free，开发盘上的 dhcpd 给地址。
#   宿主机上起假网关：检测外网时重定向到登录页。开机时钟是 1970 年。
#   一、开机走有线，时钟先用网关说的时间。
#   二、在屏上开 Wi‑Fi 页，点 Hotel-Free 那一行的「连接」：不出键盘，连上，拿到地址，说要网页登录。
#   三、热点关了再开：自己连回去。
#   四、没存：口令文件、连上过的网都没写。
#   五、登录页关了没登录：弹窗。点「再试一次」，断开、重连，登录页再打开。点「换个 Wi‑Fi」去 Wi‑Fi 页。
#   六、在屏上连有密码的 Locked，口令输错：很快报出来，连回 Hotel-Free，再查一次要不要登录。
# 该点哪里是照 desk 的屏（1280×800）定的。每一步截一张屏，在 image/out/open-wifi-shots/。
#
#   ARCH=arm64 image/docker/build.sh
#   image/open-wifi-test.sh            # 约五分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
PORT=8793
OUT=image/out/unoq
[ -f "$OUT/initramfs.cpio.gz" ] || { echo "没有镜像：先 ARCH=arm64 image/docker/build.sh"; exit 2; }
LOG=$OUT/open-wifi.log
FIFO=$OUT/open-wifi.fifo
STATE=$OUT/open-wifi-state.img
SHOTS=image/out/open-wifi-shots
rm -rf "$SHOTS"; mkdir -p "$SHOTS"
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等串口上出现第 $3 次（默认一次）「$1」，最多 $2 秒
  for _ in $(seq "$2"); do [ "$(clean | grep -ac -- "$1")" -ge "${3:-1}" ] && return 0; sleep 1; done; return 1
}
sh_do() { printf '/sh\n' >&3; sleep 2; for c in "$@"; do printf '%s\n' "$c" >&3; sleep 1; done; printf 'exit\n' >&3; sleep 2; }
CON=http://127.0.0.1:8084
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
# 截图里有没有弹窗：它的蓝按钮是屏上最大的一块蓝。
popup() { python3 -I image/png-find.py "$SHOTS/$1.png" 0071e3 8000 >/dev/null; }
shot() { api -o "$SHOTS/$1.png" "$CON/api/screen"; }
type_in() { api -X POST -d "{\"text\":\"$1\"}" "$CON/api/type" | grep '"ok":true' >/dev/null; }
tap() { api -X POST -d "{\"x\":$1,\"y\":$2}" "$CON/api/touch" | grep '"ok":true' >/dev/null; }

# 状态盘：开发盘（shell、dhcpd 在里面）和热点的配置。
D=$(mktemp -d); cp "$OUT/qing-dev.squashfs" "$D/"
printf 'interface=wlan1\ndriver=nl80211\nssid=Hotel-Free\nhw_mode=g\nchannel=1\nauth_algs=1\n' > "$D/open.conf"
printf 'interface=wlan2\ndriver=nl80211\nssid=Locked\nhw_mode=g\nchannel=1\nauth_algs=1\nwpa=2\nwpa_passphrase=right-password\nwpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\n' > "$D/locked.conf"
rm -f "$STATE"; truncate -s 200M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$D" "$STATE"; rm -rf "$D"

python3 -I - "$PORT" <<'PY' >/dev/null 2>&1 & G=$!
import sys, http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(302)
        self.send_header("Location", "http://10.0.2.2:%s/login" % sys.argv[1])
        self.send_header("Content-Length", "0")
        self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY
Q=
trap 'kill $G $Q 2>/dev/null; rm -f "$FIFO" "$STATE"' EXIT
rm -f "$FIFO" "$LOG" "$OUT/open-wifi-monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_DEV=1 QING_RTC=1970-01-01T00:00:00 QING_CONSOLE_PORT=8084 QING_MONITOR=$OUT/open-wifi-monitor.sock \
  QING_APPEND="mac80211_hwsim.radios=3 qing.exec=/usr/share/qing/test/hostapd,-B,/var/qing/open.conf qing.portal_url=http://10.0.2.2:$PORT/generate_204" \
  ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"

echo "== 一、开机走有线，时钟先用网关的"
check "串口上说要先在网页上登录" wait_for "needs a web sign-in first" 120
check "时钟没对准，先用网关说的时间" wait_for "using the time from the web server for now" 5
wait_for 'password [0-9]\{6\}' 60
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
# 两块网卡在同一台机器上：回包的源地址是本机 wlan1 的，内核默认当异常丢掉（见 wifi-reconnect-test.sh）。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local; echo 1 > /proc/sys/net/ipv4/conf/all/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/dhcpd.pid\noption subnet 255.255.255.0\noption lease 3600\n' > /tmp/dhcpd.conf" \
      "touch /tmp/leases; dhcpd -f /tmp/dhcpd.conf &"

check "开机自己连上的，不自己打开登录页" sh -c "! grep -q 'browser process started' '$LOG'"

echo "== 二、在屏上连没有密码的热点"
shot 1-home
# 弹窗左边那个是「以后再说」，登录页关了以后是「换个 Wi‑Fi」；右边那个是「去登录」「再试一次」。
check "开机连上的网要登录：弹窗在屏上" popup 1-home
check "点了「以后再说」" tap 490 455; sleep 2; shot 1-later
# 顶上的「设置」，「Wi‑Fi」那一行，再是第一个热点的「连接」。
check "开了设置页" tap 776 60; sleep 2; shot 2-settings
check "开了 Wi‑Fi 页" tap 330 338; sleep 8; shot 3-wifi
check "点了「连接」" tap 1156 443
check "关联上了，没有握手" wait_for "associated, no password on this network" 60
check "拿到了地址" wait_for "wlan0.*192\.168\.77\." 60
check "又检测了一次，要网页登录" wait_for "needs a web sign-in first" 60 2
check "人点了加入的，登录页自己打开" wait_for "opening the sign-in page" 10
check "浏览器进程起来了" wait_for "the browser process started" 20
sleep 2; shot 4-joined

echo "== 三、掉线自己重连"
sh_do "killall hostapd"
check "知道断了" wait_for "\[net\] offline" 60
sh_do "/usr/share/qing/test/hostapd -B /var/qing/open.conf"
check "自己连回来了" wait_for "\[net\] online again" 200
check "第二次也是没有密码地连的" wait_for "associated, no password on this network" 5 2
check "又检测了一次" wait_for "needs a web sign-in first" 60 3
check "自己重连的，不再打开登录页" test "$(clean | grep -c 'opening the sign-in page')" -eq 1

echo "== 四、没存"
sh_do "echo stored=\$(ls /var/qing | grep -c '^wifi')"
check "口令文件、连上过的网都没写" wait_for "^stored=0" 10
check "运行时没有重启" test "$(clean | grep -ac 'using the time from the web server for now')" -eq 1

echo "== 五、登录页关了，没登录成"
sh_do "/usr/share/qing/test/hostapd -B /var/qing/locked.conf"
tap 640 700; sleep 1   # 久没碰，屏可能暗了：第一下只点亮
check "关了登录页" tap 60 33; sleep 2; shot 5-failed
check "弹窗说还没登录成" popup 5-failed
check "点了「再试一次」" tap 787 455; sleep 1; shot 5-retry
check "断开，再连同一个网" wait_for "joining the same network again" 5
check "第三次关联上" wait_for "associated, no password on this network" 40 3
check "登录页又自己打开" wait_for "opening the sign-in page" 60 2; sleep 3; shot 5-again
check "再关了登录页" tap 60 33; sleep 2
check "点了「换个 Wi‑Fi」" tap 490 455; sleep 18   # 进页就扫；连着网时扫得慢

echo "== 六、口令输错"
shot 5-scanned
check "点了 Locked 的「连接」" tap 1156 542; sleep 2; shot 6-password
check "输了错的口令" type_in wrong-password; T=$(date +%s); sleep 1; shot 7-joining
# 以前要等满整个过程的时限再重试一次，80 多秒。
check "说口令不对，往回连" wait_for 'probably a wrong password. Going back to "Hotel-Free"' 20; shot 8-going-back
echo "       用了 $(($(date +%s) - T)) 秒"
check "回到了 Hotel-Free" wait_for 'back on "Hotel-Free"' 60
check "又检测了一次，要网页登录" wait_for "needs a web sign-in first" 60 5; sleep 1; shot 9-back
check "没有自己打开登录页" test "$(clean | grep -c 'opening the sign-in page')" -eq 2

printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
clean | grep -aE "\[net\]|\[wifi\]|the internet" | head -24
if [ -z "$fail" ]; then echo "== 没有密码的 Wi‑Fi 过了，截图在 ${SHOTS}/"; else echo "== 没过，看 ${LOG}、${SHOTS}/"; exit 1; fi
