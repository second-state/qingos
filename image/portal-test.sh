#!/usr/bin/env bash
# 登录页 Wi‑Fi 的检测在 QEMU 里（qnet::portal）：
#   1. 宿主机上先不起假网关：设备取不到，说再查。再起假网关，取 /generate_204 时重定向到登录页。内核命令行 qing.portal_url= 让设备去取它。
#      串口上要有「needs a web sign-in first」，日志里只写登录页的主机名。屏截一张，看家上的横条。
#   2. 不指假网关：QEMU 的用户态网络通着外网，设备去取真的地址，串口上要有「外网通」。宿主机要能上外网。
#
#   ARCH=arm64 image/docker/build.sh
#   image/portal-test.sh            # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
PORT=8791
OUT=image/out/unoq
[ -f "$OUT/initramfs.cpio.gz" ] || { echo "没有镜像：先 ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/portal.log
MON=$OUT/portal-monitor.sock
FIFO=$OUT/portal.fifo
SHOT=$OUT/portal-home.ppm
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }

# 假网关：过一会儿才起（刚联上时网关常常还没好）。什么都重定向到登录页，登录页的地址里带一个像 MAC 的参数（不该进日志）。
gateway() {
python3 -I - "$PORT" <<'PY' >/dev/null 2>&1 & G=$!
import sys, http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(302)
        self.send_header("Location", "http://10.0.2.2:%s/login?mac=52-54-00-12-34-56" % sys.argv[1])
        self.send_header("Content-Length", "0")
        self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY
}
G=
Q=
trap 'kill $G $Q 2>/dev/null' EXIT

boot() {  # $1：内核命令行多加的
  rm -f "$FIFO" "$MON" "$LOG"; mkfifo "$FIFO"
  ( QING_APPEND="$1" QING_MONITOR=$MON ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
}
stop() { printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO"; }

echo "== 1. 假网关"
boot "qing.portal_url=http://10.0.2.2:$PORT/generate_204"
check "第一下没有回答，说再查" wait_for "cannot find out if the internet is reachable, checking again" 120
gateway
check "再查到了：要先在网页上登录" wait_for "needs a web sign-in first" 90
check "日志里写登录页的主机名" sh -c "sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'sign-in page on 10.0.2.2:$PORT'"
check "日志里没有登录页地址里的参数" sh -c "! grep -q '52-54-00' '$LOG'"
sleep 2
rm -f "$SHOT"; python3 image/monitor.py "$MON" "screendump $PWD/$SHOT" >/dev/null
for _ in $(seq 20); do [ -s "$SHOT" ] && break; sleep 0.2; done
check "截到了家（${SHOT}）" test -s "$SHOT"
stop

echo "== 2. 真的外网"
boot ""
check "串口上说外网通" wait_for "the internet is reachable" 120
check "没说要登录" sh -c "! grep -q 'needs a web sign-in first' '$LOG'"
stop

clean | grep -aE "online|the internet|web sign-in" | head -6
if [ -z "$fail" ]; then echo "== 登录页 Wi‑Fi 的检测过了"; else echo "== 没过，看 $LOG"; exit 1; fi
