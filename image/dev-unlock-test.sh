#!/usr/bin/env bash
# 开发者口令和更新通道（docs/adr/0084），参考机型 handheld 加验收用的产品 update（屏上没有开关、配了口令），没有触摸，十字键按：
#   一、开机：不是开发者模式。控制台不让换通道。错的口令不认。
#       对的口令：屏跳到系统页问开不开，按「开启」，写开关、重启。
#   二、同一块状态盘再开机：是开发者模式。能把通道换成 beta，查更新取 beta.json。
#   三、在控制台关掉开发者模式（/api/dev/lock），它自己重启：存着的 beta 不管用，查更新取 stable.json。
#
#   MACHINE=handheld PRODUCT=update ARCH=arm64 image/docker/build.sh   # 先出镜像
#   image/dev-unlock-test.sh                                           # 约五分钟（开三次机）
set -uo pipefail
# 串口日志里有半个汉字的字节：UTF-8 的 sed 会报错退出，什么都看不到。
export LC_ALL=C
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q 'qingtest' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是 handheld 加产品 update 的镜像：先 MACHINE=handheld PRODUCT=update ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/unlock.log
STATE=$OUT/unlock-state.img
MON=$OUT/unlock-monitor.sock
FIFO=$OUT/unlock.fifo
SHOTS=$OUT/unlock-shots
HITS=$OUT/unlock-updates.log
PORT=8085
CON=http://127.0.0.1:$PORT
# image/product/update/qing.toml 的口令：只给验收用。
PASSWORD=qingtest-dev-unlock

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
  wait_for "type a sentence" 150 || return 1
  CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
  test -n "${CODE:-}"
}
gone() { for _ in $(seq 30); do kill -0 "$Q" 2>/dev/null || return 0; sleep 1; done; return 1; }
trap 'kill $Q $WEB 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { for k in "$@"; do mon "sendkey $k"; sleep 0.5; done; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
api() { curl -s -m 10 -H "X-Qing-Code: $CODE" "$CON$1" "${@:2}"; }
post() { api "$1" -X POST -d "$2"; }
# 回话 JSON 里的一项（a.b），照 JSON 写出来。
field() { python3 -c 'import json, sys
d = json.load(sys.stdin)
for k in sys.argv[1].split("."):
    d = d.get(k) if isinstance(d, dict) else None
print(json.dumps(d))' "$1"; }
not_in_log() { ! clean | grep -aq -- "$1"; }

echo "== 第一次开机：不是开发者模式"
check "开机，串口上有口令" boot
check "不是开发者模式" test "$(api /api/state | field dev)" = false
check "页上给输口令（dev_unlock）" test "$(api /api/state | field dev_unlock)" = true
check "不让换通道" sh -c "curl -s -m 10 -H 'X-Qing-Code: $CODE' -X POST -d '{\"channel\":\"beta\"}' '$CON/api/update/channel' | grep -q '开发者模式下才能换通道'"
check "错的口令不认" sh -c "curl -s -m 10 -H 'X-Qing-Code: $CODE' -X POST -d '{\"password\":\"nope\"}' '$CON/api/dev/unlock' | grep -q '口令不对'"
check "屏上没问" not_in_log "asking to turn on developer mode"
check "对的口令认了" test "$(post /api/dev/unlock "{\"password\":\"$PASSWORD\"}" | field ok)" = true
check "屏上问开不开" wait_for "asking to turn on developer mode" 5
sleep 1
shot 1-ask
# 问话那一行在系统页最后一屏：往下一格是「取消」，再往右是「开启」。
key ${ON_KEYS:-down right x}
check "人按了「开启」" wait_for "turned developer mode on on the screen" 10
check "重启（QEMU 自己退出）" gone
exec 3>&-

echo "== 第二次开机：开发者模式"
check "开机，串口上有口令" boot
check "是开发者模式" test "$(api /api/state | field dev)" = true
check "页上不再给输口令" test "$(api /api/state | field dev_unlock)" = false
check "能换成 beta" test "$(post /api/update/channel '{"channel":"beta"}' | field ok)" = true
check "通道是 beta" test "$(api /api/state | field update.channel)" = '"beta"'
: > "$HITS"
api /api/update >/dev/null
check "查更新取 beta.json" grep -q '/handheld/beta.json' "$HITS"
check "在控制台关开发者模式" test "$(post /api/dev/lock '{}' | field ok)" = true
check "重启（QEMU 自己退出）" gone
exec 3>&-

echo "== 第三次开机：在控制台关了开发者模式，设置里还存着 beta"
check "开机，串口上有口令" boot
check "不是开发者模式" test "$(api /api/state | field dev)" = false
check "通道回到 stable" test "$(api /api/state | field update.channel)" = '"stable"'
: > "$HITS"
api /api/update >/dev/null
check "查更新取 stable.json" sh -c "grep -q '/handheld/stable.json' '$HITS' && ! grep -q beta.json '$HITS'"

[ -z "$fail" ] && echo "全部通过（截图 $SHOTS/1-ask 上是问话）" || { echo "有没过的，日志：$LOG，截图：$SHOTS"; exit 1; }
