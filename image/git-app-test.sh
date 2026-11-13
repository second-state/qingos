#!/usr/bin/env bash
# 从别的仓库钉进镜像的 app（[[image.git]]，image/build.sh）在 QEMU 里验：装上了，开到前台，端口开着，连进去能收到一行。
#   PRODUCT=vibeplay MACHINE=game ARCH=arm64 image/docker/build.sh   # 先出镜像
#   image/git-app-test.sh                         # VibePlay：连上就收到 link.noise 那一行
#   APP=echo EXPECT=ping image/git-app-test.sh    # 测试 app echo：发 ping，收回 ping
#   FRONT=skyfire image/git-app-test.sh           # 写了 background 的（ADR 0042）：开着别的游戏，照样连得上
# 宿主机的 7342 转到虚拟机的 7342（PORT= 换）。开发者模式开着：控制台的 /api/full 替人开 app。
set -uo pipefail
cd "$(dirname "$0")/.."
OUT=image/out/unoq
APP=${APP:-vibebuddy}
EXPECT=${EXPECT:-link.noise}
FRONT=${FRONT:-$APP}
PORT=${PORT:-7342}
LOG=$OUT/git-app.log
FIFO=$OUT/git-app.fifo
[ -f "$OUT/rootfs/apps/$APP/app.toml" ] || { echo "镜像里没有 $APP：先 PRODUCT=vibeplay MACHINE=game ARCH=arm64 image/docker/build.sh"; exit 1; }
rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_SCREEN=720x480 QING_MONITOR=$OUT/git-app-monitor.sock QING_DEV=1 ARCH=arm64 \
  QING_FWD="tcp:127.0.0.1:$PORT-:$PORT" image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }

check "开机" wait_for "它在等你说话" 150
code=$(clean | grep -o '口令 [0-9]\{4\}' | head -1 | cut -d' ' -f2)
apps=$(curl -s -H "X-Qing-Code: $code" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/apps")
check "$APP 装上了，在跑" python3 -I -c 'import json, sys
a = [x for x in json.loads(sys.argv[1]) if x.get("name") == sys.argv[2]]
sys.exit(0 if a and a[0].get("running") else 1)' "$apps" "$APP"
if [ "$FRONT" != "$APP" ]; then
  check "$APP 在后台收连接" wait_for "\[call\] $APP 在后台收连接" 10
fi
curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "{\"app\":\"$FRONT\"}" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/full"
check "开了 ${FRONT}：${APP} 的端口 $PORT 开着" wait_for "\[listen\] $APP $PORT 开了" 10
# 连上先等三秒，看它先说什么；没说就发一行 ping。收到的第一行要有 $EXPECT。
got=$(python3 -I - "$PORT" <<'PY'
import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=3)
def line():
    buf = b""
    while b"\n" not in buf:
        part = s.recv(4096)
        if not part:
            break
        buf += part
    return buf.split(b"\n")[0]
try:
    first = line()
except socket.timeout:
    s.sendall(b"ping\n")
    first = line()
print(first.decode(errors="replace").strip())
PY
)
check "连上收到一行，有「${EXPECT}」（${got:0:80}）" grep -q -- "$EXPECT" <<< "$got"
check "日志说来了 10.0.2.2" wait_for "\[listen\] $APP $PORT 来了 10.0.2.2" 3
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== $APP 装在镜像里，连得上"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
