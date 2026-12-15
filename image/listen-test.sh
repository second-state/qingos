#!/usr/bin/env bash
# app 在局域网上等别人连进来，系统替它回 mDNS（ADR 0035），在 QEMU 里验。要对上：
#   echo（crates/full-echo）装在状态盘上。开机时它停着（整屏 app 不在前台），日志里没有开端口；
#   控制台 /api/full 开它：日志说开了 7343；Mac 上 nc 连进去发一行，收回同一行；日志说来了 10.0.2.2；
#   日志说替它回 mDNS，实例 echo-test；
#   合上盖子：端口撤了、连接断了、mDNS 撤了；打开盖子再开，又能收发；
#   收发的内容不进日志。
# echo 不进镜像：这里编好放进状态盘的 /var/qing/apps。宿主机的 7343 转到虚拟机的 7343（7342 留给 VibePlay 预装的 vibebuddy，这里不用）。
# mDNS 的回答在这里只看日志：QEMU 的用户态网络转 UDP 时，单播问的回答回不到宿主机（问 qing.local 的 A 也一样）。
# 回答本身在 qnet 的测试里验：真开一个应答器，单播问服务（Linux 上跑，image/docker 的容器里也行）。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/listen-test.sh                            # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^home *= *"full"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
PORT=${LISTEN_PORT:-7343}
LOG=$OUT/listen.log
STATE=$OUT/listen-state.img
FIFO=$OUT/listen.fifo

echo "== 编 echo（wasm，再编成 arm64 的本机码）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-echo || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/echo/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/full-echo/app.toml "$STATE_DIR/apps/echo/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_echo.wasm "$STATE_DIR/apps/echo/.native/echo.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$OUT/listen-monitor.sock QING_DEV=1 ARCH=arm64 \
  QING_FWD="tcp:127.0.0.1:$PORT-:7343" image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
wait_n() {  # 等「$1」出现第 $2 次，最多 $3 秒
  for _ in $(seq "$3"); do [ "$(clean | grep -c -- "$1")" -ge "$2" ] && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
api() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "$2" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/$1"; }
# 发几行、收回来的（echo 收到 bye 就关）。
# Mac 的 nc 读到输入的结尾就退出，收不到回话：发完再等两秒。
talk() { { printf '%s\nbye\n' "$1"; sleep 2; } | nc -w 5 127.0.0.1 "$PORT" 2>/dev/null; }
# 连上发一行，3 秒里收不回来就算断着（hostfwd 在宿主机这头总是先接下，所以不看连不连得上）。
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

check "开机" wait_for "type a sentence" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
! clean | grep "\[listen\] echo" >/dev/null; check "echo 停着，没开端口" test $? -eq 0
api full '{"app":"echo"}'
check "开了 echo：端口开了" wait_for "\[listen\] echo 7343 open" 5
check "mDNS 回 echo-test" wait_for "\[mdns\] echo answers _qing-echo._tcp: instance \"echo-test\"" 3
SECRET="hello-from-mac-$$"
got=$(talk "$SECRET")
check "nc 发一行，收回同一行（${got}）" test "$got" = "$SECRET"
check "日志说来了 10.0.2.2" wait_for "\[listen\] echo 7343 connected 10.0.2.2" 3
check "bye 以后日志说走了" wait_for "\[listen\] echo 7343 disconnected 10.0.2.2" 3
api lid '{"closed":true}'
check "合上盖子：端口撤了" wait_for "\[listen\] echo 7343 closed" 5
check "合上盖子：mDNS 撤了" wait_for "\[mdns\] echo withdrew _qing-echo._tcp" 3
check "合着时收不到回话" dead
api lid '{"closed":false}'
check "打开盖子：端口又开了" wait_n "\[listen\] echo 7343 open" 2 5
got=$(talk again)
check "打开盖子又能收发（${got}）" test "$got" = again
! clean | grep -q -- "$SECRET"; check "收发的内容不进日志" test $? -eq 0
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== app 等连和 mDNS 在 QEMU 里走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
