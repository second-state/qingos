#!/usr/bin/env bash
# 整屏 app 知道自己在不在前台（ADR 0082），在 QEMU 里验。要对上：
#   echo（crates/full-echo，清单加 background = true）装在状态盘上，开发者模式开机；起来时问到的是 0；
#   打开它：1；叠上菜单层：0；收起：1；合上盖子：0；打开：1；换到 block：0，block 到了前台；
#   echo 收到的事件按顺序是 1 0 1 0 1 0（起来时问到的记成 s0）。
# echo 在后台也开着端口：Mac 上用 nc 问它 front、fronts。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/front-test.sh                                               # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^home *= *"full"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
PORT=${LISTEN_PORT:-7343}
LOG=$OUT/front.log
STATE=$OUT/front-state.img
FIFO=$OUT/front.fifo
MON=$OUT/front-monitor.sock

echo "== 编 echo 和 block（wasm，再编成 arm64 的本机码），echo 的清单加 background"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-echo -p full-block || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/echo/.native" "$STATE_DIR/apps/block/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
{ cat crates/full-echo/app.toml; echo 'background  = true'; } > "$STATE_DIR/apps/echo/app.toml"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_echo.wasm "$STATE_DIR/apps/echo/.native/echo.cwasm" aarch64-unknown-linux-musl || exit 1
cp crates/full-block/app.toml "$STATE_DIR/apps/block/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_block.wasm "$STATE_DIR/apps/block/.native/block.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 \
  QING_FWD="tcp:127.0.0.1:$PORT-:7343" image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
api() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "$2" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/$1"; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
# 发一行、收回话（echo 收到 bye 就关）。
talk() { { printf '%s\nbye\n' "$1"; sleep 2; } | nc -w 5 127.0.0.1 "$PORT" 2>/dev/null; }
front_is() { local got; got=$(talk front); check "$1（问到 ${got}）" test "$got" = "$2"; }

check "开机" wait_for "type a sentence\|password [0-9]\{6\}" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "echo 在后台开着端口" wait_for "\[listen\] echo 7343 open" 10
front_is "起来以后还没打开：不在前台" 0
api full '{"app":"echo"}'; sleep 2
front_is "打开 echo：在前台" 1
mon "sendkey esc"; sleep 1.5
front_is "叠上菜单层：不在前台" 0
mon "sendkey x"; sleep 1.5
front_is "菜单层上按 A 接着玩：回到前台" 1
api lid '{"closed":true}'; sleep 1.5
check "合上盖子：日志说 echo 不在前台了" test "$(clean | grep -c '\[app\] echo is not in the foreground')" -eq 2
api lid '{"closed":false}'; sleep 3
front_is "打开盖子：回到前台" 1
api full '{"app":"block"}'; sleep 2
front_is "换到 block：echo 不在前台" 0
check "block 到了前台" wait_for "\[app\] block is in the foreground" 3
got=$(talk fronts)
check "echo 收到的事件按顺序（${got}）" test "$got" = "s0 1 0 1 0 1 0"
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== 在不在前台在 QEMU 里走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
