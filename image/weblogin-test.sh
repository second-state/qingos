#!/usr/bin/env bash
# 在设备上登录「登录页 Wi‑Fi」（ADR 0079）在 QEMU 里的验收。浏览器进程是 qbrowser，链接 Gloria。
# 宿主机上起假网关（image/weblogin-gateway.py）：没登录时什么都引到登录页，表单填对了才放行。走一遍：
#   一、开机：检测出要登录，家上弹窗。
#   二、点弹窗的「去登录」：开浏览器的页，画出登录页（样式表、脚本都是另取的）。
#   三、点房间号、口令两格，用屏上的键盘填；勾同意；点「连接」。页里的脚本算口令再提交。
#   四、网关放行：设备再测一次外网，通了，页自己关，弹窗说能上网了。
# 该点哪里是在截图里找颜色算的（image/png-find.py）。每一步截一张屏，放在 image/out/weblogin-shots/。
#
#   ARCH=arm64 image/docker/build.sh      # 机型的配置要有 [browser]（desk 有）
#   image/weblogin-test.sh [gbk]          # 约两分钟。写 gbk：登录页用 GBK 编码发
#   image/weblogin-test.sh heap           # 登录页换成一张只要内存的页（脚本的对象）：验引擎的堆上限
#   image/weblogin-test.sh dom            # 同上，往页里加元素：验引擎的排版上限
# 上面两种验的是：浏览器进程停了，屏上说了，系统照常。
#   image/weblogin-test.sh img            # 登录页换成一张要很多大图片的页：放不下的不画，浏览器进程还在
#   image/weblogin-test.sh drag           # 登录页换成一张要用手指拖的页：拖滑块、滚页，走 QEMU 的触摸设备
# Long Mini 的机型和屏（480×320，riscv64）：
#   MACHINE=longmini PRODUCT=<产品的目录> ARCH=riscv64 image/docker/build.sh   # 机型的配置不联网，要产品配置写 [net] dhcp = true
#   ARCH=riscv64 QING_SCREEN=480x320 image/weblogin-test.sh
set -uo pipefail
cd "$(dirname "$0")/.."
PORT=8792
ARCH=${ARCH:-arm64}
export ARCH
if [ "$ARCH" = riscv64 ]; then OUT=image/out/musepipro; else OUT=image/out/unoq; fi
[ -x "$OUT/rootfs/bin/qbrowser" ] || { echo "镜像里没有 qbrowser：配置写 [browser]，再 ARCH=$ARCH image/docker/build.sh"; exit 2; }
LOG=$OUT/weblogin.log
GW=$OUT/weblogin-gateway.log
MON=$OUT/weblogin-monitor.sock
FIFO=$OUT/weblogin.fifo
SHOTS=image/out/weblogin-shots
rm -rf "$SHOTS"; mkdir -p "$SHOTS"; rm -f "$GW"; : > "$GW"
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
gw_wait() { for _ in $(seq "$2"); do grep -q -- "$1" "$GW" && return 0; sleep 1; done; return 1; }
CON=http://127.0.0.1:8083
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
shot() { api -o "$SHOTS/$1.png" "$CON/api/screen"; }
# 在屏上找一种颜色的那一块，点它的中心。等它出现最多 $3 秒。
tap() {
  local at
  for _ in $(seq "${3:-10}"); do
    shot "$2"
    at=$(python3 -I image/png-find.py "$SHOTS/$2.png" "$1") && break
    at=; sleep 1
  done
  [ -n "$at" ] || return 1
  set -- $at
  api -X POST -d "{\"x\":$1,\"y\":$2}" "$CON/api/touch" | grep -q '"ok":true'
}
# 手指从一种颜色的那一块的中心拖开（$3、$4 是往右、往下多少个像素）。走 QEMU 的触摸设备，不走控制台。
drag() {
  shot "$2"
  python3 -I - "$OUT/qmp.sock" "$SHOTS/$2.png" "$3" "$4" $(python3 -I image/png-find.py "$SHOTS/$2.png" "$1") <<'PY'
import json, socket, struct, sys, time
sock, png, dx, dy, x, y = sys.argv[1], sys.argv[2], *map(int, sys.argv[3:7])
w, h = struct.unpack(">II", open(png, "rb").read()[16:24])
s = socket.socket(socket.AF_UNIX); s.connect(sock); f = s.makefile("rw"); f.readline()
def say(cmd, **args):
    f.write(json.dumps({"execute": cmd, "arguments": args}) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "error" in r: sys.exit(str(r))
        if "return" in r: return
def at(px, py):
    say("input-send-event", events=[{"type": "abs", "data": {"axis": a, "value": v * 32767 // n}} for a, v, n in (("x", px, w), ("y", py, h))])
def button(down):
    say("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
say("qmp_capabilities")
at(x, y); time.sleep(.1); button(True)
for i in range(1, 21):
    time.sleep(.03); at(x + dx * i // 20, y + dy * i // 20)
time.sleep(.1); button(False)
PY
}
type_in() { api -X POST --data-binary "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")" "$CON/api/type" | grep -q '"ok":true'; }

python3 -I image/weblogin-gateway.py "$PORT" "$GW" ${1:-} >/dev/null 2>&1 & G=$!
Q=
trap 'kill $G $Q 2>/dev/null; rm -f "$FIFO"' EXIT
rm -f "$FIFO" "$MON" "$LOG"; mkfifo "$FIFO"
( QING_DEV=1 QING_APPEND="qing.portal_url=http://10.0.2.2:$PORT/generate_204" QING_MONITOR=$MON QING_CONSOLE_PORT=8083 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"

echo "== 一、开机，检测出要登录"
check "串口上说要先在网页上登录" wait_for "needs a web sign-in first" 150
# 慢的机器上外网的检测比控制台先说完：等控制台打出口令再取。
wait_for 'password [0-9]\{6\}' 60
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
sleep 3; shot 1-home

echo "== 二、弹窗，点「去登录」"
# 弹窗的蓝按钮是屏上最大的一块蓝，就是「去登录」。屏小按钮也小；深色的家（产品配置写了 [screen.layout]）蓝得浅一些。
if [ "$(python3 -I -c 'import struct,sys; print(struct.unpack(">I", open(sys.argv[1],"rb").read()[16:20])[0])' "$SHOTS/1-home.png")" = 480 ]; then MIN=1500; else MIN=8000; fi
AT=$(python3 -I image/png-find.py "$SHOTS/1-home.png" 0071e3 $MIN || python3 -I image/png-find.py "$SHOTS/1-home.png" 5b9dff 4000)
check "弹窗在屏上" test -n "$AT"
check "点了弹窗的「去登录」" sh -c "set -- $AT; curl -s -m 20 -H 'X-Qing-Code: $CODE' -X POST -d \"{\\\"x\\\":\$1,\\\"y\\\":\$2}\" $CON/api/touch | grep -q '\"ok\":true'"
check "浏览器进程起来了" wait_for "the browser process started" 20
WANT="/welcome /login /style.css /portal.js"
case "${1:-}" in heap|dom|img|drag) WANT="/welcome /login" ;; esac
check "网关发了过渡页，页照 meta refresh 跳到登录页（正常的那张连同样式表、脚本）" sh -c "for f in $WANT; do for _ in \$(seq 30); do grep -q \"GET \$f\" '$GW' && break; sleep 1; done; grep -q \"GET \$f\" '$GW' || exit 1; done"

if [ "${1:-}" = img ]; then
  echo "== 三、页一直加大图片"
  check "20 张图片都有了结果，页还在跑" gw_wait "GET /alive" 90
  check "引擎说了有图片放不下" sh -c "sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'image limit of the page'"
  sleep 2; shot 2-pictures
  check "放得下的图片画出来了（全黑的大图）" sh -c "python3 -I image/png-find.py '$SHOTS/2-pictures.png' 000000 50000 >/dev/null"
  check "日志里没有登录页地址里的参数" sh -c "! grep -q '52-54-00' '$LOG'"
  check "浏览器进程没停" sh -c "! sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'the browser process exited'"
  printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
  if [ -z "$fail" ]; then echo "== 图片放不下的页还在，过了，截图在 ${SHOTS}/"; else echo "== 没过，看 ${LOG}、${GW}、${SHOTS}/"; exit 1; fi
  exit 0
fi

if [ "${1:-}" = heap ] || [ "${1:-}" = dom ]; then
  echo "== 三、页一直要内存"
  check "浏览器进程隔离着（内存上限设上了）" wait_for "the browser process started.*isolated)" 5
  check "浏览器进程停了" wait_for "the browser process exited" 120
  check "是引擎停的：到了它的上限" sh -c "sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'this page uses too much memory'"
  sleep 2; shot 2-stopped
  check "系统照常：控制台还答话，屏还画得出" sh -c "test -s '$SHOTS/2-stopped.png' && python3 -I image/png-find.py '$SHOTS/2-stopped.png' d70015 1 >/dev/null; curl -s -m 10 -o /dev/null -w '%{http_code}' -H 'X-Qing-Code: $CODE' $CON/api/screen | grep -q 200"
  check "运行时没有重启" sh -c "test \$(sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -ac 'password [0-9]\{6\}') -le 2"
  printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
  clean | grep -aiE "browser|out of memory|oom|Killed process|too much memory" | head -12
  if [ -z "$fail" ]; then echo "== 要内存的页（$1）被停下，过了，截图在 ${SHOTS}/"; else echo "== 没过，看 ${LOG}、${SHOTS}/"; exit 1; fi
  exit 0
fi

if [ "${1:-}" = drag ]; then
  echo "== 三、用手指拖"
  for _ in $(seq 15); do shot 2-drag; python3 -I image/png-find.py "$SHOTS/2-drag.png" c8e6ff >/dev/null && break; sleep 1; done
  check "拖滑块" drag c8e6ff 2-drag 200 0
  check "页收到了触摸" gw_wait "GET /slid" 10
  check "在别处往上拖" drag ffe6c8 3-drag 0 -200
  check "页滚了" gw_wait "GET /scrolled" 10
  sleep 1; shot 4-scrolled
  check "屏上的滑块滚出去了" sh -c "! python3 -I image/png-find.py '$SHOTS/4-scrolled.png' c8e6ff >/dev/null"
  check "拖滑块时页没滚" sh -c "! grep -q 'GET /bad' '$GW'"
  printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
  if [ -z "$fail" ]; then echo "== 手指拖过了，截图在 ${SHOTS}/"; else echo "== 没过，看 ${LOG}、${GW}、${SHOTS}/"; exit 1; fi
  exit 0
fi

echo "== 三、填表，提交"
check "点了房间号那一格" tap c8e6ff 2-login 15
sleep 1; shot 3-keyboard
check "用屏上的键盘填了房间号" type_in 1208
sleep 1
check "点了口令那一格" tap ffe6c8 4-room 10
sleep 1
check "填了口令" type_in qing2026
sleep 1
check "勾了同意" tap c8ffc8 5-pw 10
sleep 1
check "点了「连接」" tap dc2828 6-agree 10
check "网关收到的表单是对的（房间号、同意、脚本算的口令、cookie）" gw_wait "POST /auth room=1208 agree=on token=T[0-9a-f]* cookie=sid=s42 -> ok" 15

echo "== 四、放行以后"
check "设备再测，外网通了" wait_for "the internet is reachable" 30
shot 7-online
sleep 4; shot 8-after
# 登录页的格子不在屏上了。弹窗、横条摘没摘，qscreen 的单元测试管。
check "页关了" sh -c "grep -q 'web sign-in done' '$LOG' && ! python3 -I image/png-find.py '$SHOTS/8-after.png' c8e6ff >/dev/null"
check "日志里没有登录页地址里的参数" sh -c "! grep -q '52-54-00' '$LOG'"
check "日志里没有填的口令" sh -c "! grep -q 'qing2026' '$LOG'"
check "没有错的提交" sh -c "! grep -q -- '-> bad' '$GW'"

printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
clean | grep -aE "the internet|web sign-in|browser|script error" | head -12
if [ -z "$fail" ]; then echo "== 在设备上登录登录页 Wi‑Fi 过了，截图在 ${SHOTS}/"; else echo "== 没过，看 ${LOG}、${GW}、${SHOTS}/"; exit 1; fi
