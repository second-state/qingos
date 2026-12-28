#!/usr/bin/env bash
# 后台收连接、叫人（ADR 0042），在 QEMU 里验。要对上：
#   echo（crates/full-echo，清单加上 background = true）装在状态盘上，开发者模式开机（后装的只有开发者模式下认 background）；
#   开机就开端口（不用开它到前台）；开着 block（crates/full-block，也装在状态盘上）时，Mac 上 nc 连 echo 发「call 一句话」：block 停下，叠一层写着这句话；
#   按 B 接着玩，叠层收起；30 秒里再叫不成；过了 30 秒再叫，按 A 换到 echo；
#   合上盖子：后台的端口也撤了，叫不了。
# 截图放在 image/out/unoq/call-shots/。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/call-test.sh                                                # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^home *= *"full"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
PORT=${LISTEN_PORT:-7343}
LOG=$OUT/call.log
STATE=$OUT/call-state.img
FIFO=$OUT/call.fifo
MON=$OUT/call-monitor.sock
SHOTS=$OUT/call-shots
mkdir -p "$SHOTS"

echo "== 编 echo（wasm，再编成 arm64 的本机码），清单加 background；block 当前台的游戏"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-echo -p full-block || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/echo/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
{ cat crates/full-echo/app.toml; echo 'background  = true'; } > "$STATE_DIR/apps/echo/app.toml"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_echo.wasm "$STATE_DIR/apps/echo/.native/echo.cwasm" aarch64-unknown-linux-musl || exit 1
mkdir -p "$STATE_DIR/apps/block/.native"
cp crates/full-block/app.toml "$STATE_DIR/apps/block/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_block.wasm "$STATE_DIR/apps/block/.native/block.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 \
  QING_FWD="tcp:127.0.0.1:$PORT-:7343" image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
api() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "$2" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/$1"; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 发一行、收回话（echo 收到 bye 就关）。Mac 的 nc 读到输入的结尾就退出：发完再等两秒。
talk() { { printf '%s\nbye\n' "$1"; sleep 2; } | nc -w 5 127.0.0.1 "$PORT" 2>/dev/null; }
# 连上发一行，3 秒里收不回来就算断着（hostfwd 在宿主机这头总是先接下）。
dead() {
  python3 -I - "$PORT" <<'PY'
import socket, sys
try:
    s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=3)
    s.sendall(b"ping\n")
    sys.exit(1 if s.recv(16) else 0)
except OSError:
    sys.exit(0)
PY
}

check "开机" wait_for "type a sentence\|password [0-9]\{6\}" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "echo 在后台收连接" wait_for "\[call\] echo accepts connections in the background" 10
check "没开到前台，端口就开着" wait_for "\[listen\] echo 7343 open" 10
api full '{"app":"block"}'; sleep 3
shot playing
got=$(talk "call Claude needs you")
check "叫成了（${got}）" test "$got" = called
check "日志说 echo 停下了 block" wait_for "\[call\] echo paused block" 3
sleep 1; shot calling
mon "sendkey z"; sleep 1.5
shot resumed
got=$(talk "call again")
check "30 秒里再叫不成（${got}）" test "$got" = "not called"
echo "   等 30 秒再叫……"; sleep 30
got=$(talk "call Look at this")
check "过了 30 秒又叫成了（${got}）" test "$got" = called
sleep 1; mon "sendkey x"; sleep 1.5
check "按 A：人去看 echo" wait_for "\[call\] the person opened echo" 3
shot went
api lid '{"closed":true}'
check "合上盖子：后台的端口也撤了" wait_for "\[listen\] echo 7343 closed" 5
check "合着时收不到回话" dead
api lid '{"closed":false}'
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
for f in "$SHOTS"/*.ppm; do sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null 2>&1 && rm -f "$f"; done
if [ -z "$fail" ]; then echo "== 后台收连接、叫人在 QEMU 里走通了，截图在 $SHOTS"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
