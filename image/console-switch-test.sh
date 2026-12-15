#!/usr/bin/env bash
# 控制台和自动升级的开关（ADR 0080），参考机型 handheld 加验收用的产品 update，不开开发者模式，没有触摸，十字键按：
#   一、开机：控制台开着（参考机型没写 default_on），串口上有 6 位口令，控制台的日志里没有它；开机 60 秒后自己查了更新。
#   二、设置 → 系统：关掉自动升级、关掉控制台。端口马上不通。
#   三、同一块状态盘再开机：控制台还关着，端口不通；过了 60 秒也没自己查更新。
#   四、系统页点「检查」：查了一次。打开控制台：端口通了，这次开机的口令能用。
#
#   MACHINE=handheld PRODUCT=update ARCH=arm64 image/docker/build.sh   # 先出镜像
#   image/console-switch-test.sh                                       # 约五分钟（开两次机）
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q 'qingtest' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是 handheld 加产品 update 的镜像：先 MACHINE=handheld PRODUCT=update ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/switch.log
STATE=$OUT/switch-state.img
MON=$OUT/switch-monitor.sock
FIFO=$OUT/switch.fifo
SHOTS=$OUT/switch-shots
HITS=$OUT/switch-updates.log
PORT=8084
CON=http://127.0.0.1:$PORT

# 假的升级服务：记下每个请求的路径，回 404。
: > "$HITS"
python3 -I - "$HITS" <<'PY' &
import http.server, sys
hits = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(hits, "a") as f:
            f.write(self.path + "\n")
        self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers()
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8792), H).serve_forever()
PY
WEB=$!

rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state "$STATE"
rm -f "$FIFO"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -a -q -- "$1" && return 0; sleep 1; done
  return 1
}
boot() {
  rm -f "$MON"
  ( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_CONSOLE_PORT=$PORT ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
}
trap 'kill $Q $WEB 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { for k in "$@"; do mon "sendkey $k"; sleep 0.5; done; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 控制台的状态码：连不上（端口没人听，QEMU 把连接断掉）是 000。
status() { curl -s -m 5 -o /dev/null -w '%{http_code}' -H "X-Qing-Code: ${CODE:-}" "$CON/api/state" 2>/dev/null; }
updates() { grep -c 'stable.json' "$HITS" 2>/dev/null || true; }
# 家上往上选到「设置」，进系统页（和 image/game-test.sh 一样）。
to_system() { key down up x; sleep 0.5; key down x; sleep 0.5; }

echo "== 第一次开机"
boot
check "开机" wait_for "type a sentence" 150
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "串口上有 6 位口令（${CODE:-无}）" test -n "${CODE:-}"
check "控制台答话（$(status)）" test "$(status)" = 200
check "控制台的日志里没有口令" sh -c "! curl -s -m 10 -H 'X-Qing-Code: $CODE' '$CON/api/syslog?n=0&format=text' | grep -q '$CODE'"
check "开机 60 秒后自己查了更新" sh -c 'for _ in $(seq 90); do [ "$(grep -c stable.json '"$HITS"')" -ge 1 ] && exit 0; sleep 1; done; exit 1'
to_system
shot 1-system
# 系统页分四页（720×480）：一、语言、电源；二、系统升级、自动升级；三、版本、设备；四、时区、控制台。
# 进页时没有选中框，往下一格是第一个能按的；翻页后也是。第一页往下五格到「下一页」。
# 关自动升级：翻到第二页，往下两格是它。关控制台：再翻两页，往下一格是它。
key ${AUTO_KEYS:-down down down down down x down down x}
sleep 1
key ${CONSOLE_KEYS:-down down x down down x down x}
sleep 1
shot 1-off
check "关了控制台，端口不通（$(status)）" test "$(status)" = 000
n1=$(updates)
echo "/reboot" >&3
check "重启（QEMU 自己退出）" sh -c "for _ in \$(seq 30); do kill -0 $Q 2>/dev/null || exit 0; sleep 1; done; exit 1"
exec 3>&-

echo "== 第二次开机：同一块状态盘"
boot
check "开机" wait_for "type a sentence" 150
check "串口说控制台关着" wait_for "\[console\] off" 5
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "控制台还关着，端口不通（$(status)）" test "$(status)" = 000
sleep 75
check "关了自动升级：过了 60 秒没自己查（$n1 → $(updates)）" test "$(updates)" = "$n1"
to_system
shot 2-system
key ${CHECK_KEYS:-down down down down down x down x}
sleep 3
check "点「检查」查了一次（$n1 → $(updates)）" test "$(updates)" -gt "$n1"
# 选中框在「检查」上：往下三格到「下一页」，翻两页，往下一格是控制台。
key ${CONSOLE_ON_KEYS:-down down down x down down x down x}
sleep 1
shot 2-on
check "打开控制台，端口通了，这次的口令能用（$(status)）" test "$(status)" = 200

[ -z "$fail" ] && echo "全部通过" || { echo "有没过的，日志：$LOG，截图：$SHOTS"; exit 1; }
