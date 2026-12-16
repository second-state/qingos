#!/usr/bin/env bash
# 感知进程（ADR 0066），在 QEMU 里验。产品配置 sense 写了 [sense] fake = true：感知进程不读摄像头，自己编一张脸。要对上：
#   运行时起了感知进程，它说就绪、来源是 fake；
#   sensed（crates/sense-test，写了 sense = true）装在状态盘上，开发者模式开机（后装的只有开发者模式下认 sense）；
#   它收到感知信号：脸来过、走过（编的脸 12 秒一轮），最后一条是 face，不带协议的 event 字段；
#   一秒不超过 10 条；感知信号不进日志；
#   控制台关了摄像头，感知进程停下、信号不再来；再开又来（ADR 0070）。
#
#   PRODUCT=sense ARCH=arm64 image/docker/build.sh   # 先出参考机型 desk 加产品配置 sense 的镜像
#   image/sense-test.sh                              # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[sense\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是带感知进程的镜像：先 PRODUCT=sense ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/sense.log
STATE=$OUT/sense-state.img
FIFO=$OUT/sense.fifo

echo "== 编 sensed（wasm，再编成 arm64 的本机码）"
cargo build --release --quiet --target wasm32-unknown-unknown -p sense-test || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/sensed/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/sense-test/app.toml "$STATE_DIR/apps/sensed/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/sense_test.wasm "$STATE_DIR/apps/sensed/.native/sensed.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_STATE=$STATE QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
# sensed.results 回的那一份：{count, came, left, last}。
results() {
  curl -s -H "X-Qing-Code: $code" -X POST -d '{"tool":"sensed.results"}' "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/call" | python3 -I -c 'import json,sys
def f(v):
    if isinstance(v,dict):
        if "count" in v and "last" in v: return v
        vs=v.values()
    elif isinstance(v,list): vs=v
    else: return None
    for x in vs:
        r=f(x)
        if r is not None: return r
print(json.dumps(f(json.load(sys.stdin))))'
}
field() { python3 -I -c 'import json,sys; v=json.load(sys.stdin) or {}; print(eval(sys.argv[1], {}, {"v": v}))' "$1"; }

check "开机" wait_for "type a sentence" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "起了感知进程" wait_for "sense process pid" 5
check "感知进程就绪，来源是 fake" wait_for "\[sense\] ready: source fake" 5
a=$(results); t0=$(date +%s)
echo "  开始：$a"
sleep 25
b=$(results); t1=$(date +%s)
echo "  25 秒后：$(echo "$b" | field 'dict(count=v.get("count"), came=v.get("came"), left=v.get("left"))')"
check "收到了感知信号" test "$(echo "$b" | field 'v.get("count", 0)')" -gt 0
check "脸来过" test "$(echo "$b" | field 'v.get("came", 0)')" -gt 0
check "脸走过" test "$(echo "$b" | field 'v.get("left", 0)')" -gt 0
check "最后一条是 face，不带 event" test "$(echo "$b" | field 'v["last"].get("what") == "face" and "event" not in v["last"]')" = True
n=$(( $(echo "$b" | field 'v.get("count", 0)') - $(echo "$a" | field 'v.get("count", 0)') ))
secs=$(( t1 - t0 ))
check "一秒不超过 10 条（$secs 秒 $n 条）" test "$n" -le $(( secs * 10 + 10 ))
! clean | grep -q -- "browDown"; check "感知信号不进日志" test $? -eq 0
api() { curl -s -H "X-Qing-Code: $code" "$@"; }
URL="http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/sense"
api -X POST -d '{"camera":false}' "$URL" >/dev/null
check "关了摄像头，感知进程停了" wait_for "\[sense\] the camera is off" 5
check "控制台说没在跑" test "$(api "$URL" | field 'v.get("camera") is False and v.get("running") is False')" = True
c1=$(results | field 'v.get("count", 0)'); sleep 3; c2=$(results | field 'v.get("count", 0)')
check "关着没有信号（${c1} → ${c2}）" test "$c1" = "$c2"
api -X POST -d '{"camera":true}' "$URL" >/dev/null
ready2() { for _ in $(seq 10); do [ "$(clean | grep -c '\[sense\] ready')" -ge 2 ] && return 0; sleep 1; done; return 1; }
check "再开，感知进程又就绪" ready2
sleep 3; c3=$(results | field 'v.get("count", 0)')
check "再开有信号（${c2} → ${c3}）" test "$c3" -gt "$c2"
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== 感知进程在 QEMU 里走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
