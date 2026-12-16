#!/usr/bin/env bash
# 整屏 app 交 640×480 的真彩画面（ADR 0036），在 QEMU 里验。要对上：
#   color（crates/full-color）装在状态盘上。屏 720×480：开它，截屏。画面不放大，放在中间，左右各 40 个黑点；
#   左上角红、右下角蓝、上半八条色带；按住右键，白块往右挪；
#   屏 480×320 再开一次机：color 起不来，日志说要 640×480 的屏、这台的屏是 480×320。
# color 不进镜像：这里编好放进状态盘的 /var/qing/apps。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/frame-test.sh                                              # 约四分钟（开两次机）
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^home *= *"full"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/frame.log
SHOTS=$OUT/frame-shots
STATE=$OUT/frame-state.img
MON=$OUT/frame-monitor.sock
FIFO=$OUT/frame.fifo

echo "== 编 color（wasm，再编成 arm64 的本机码）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-color || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/color/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/full-color/app.toml "$STATE_DIR/apps/color/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_color.wasm "$STATE_DIR/apps/color/.native/color.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
# 开机：屏是 $1（宽x高），同一块状态盘，日志写到 $LOG。
boot() {
  rm -f "$MON"
  ( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=$1 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
}
quit() { printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; exec 3>&-; wait $Q 2>/dev/null; }
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 截图上一个点的颜色对不对：look 图 x y 颜色名（black red green blue yellow cyan magenta white）。
look() {
  python3 -I - "$SHOTS/$1.ppm" "$2" "$3" "$4" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, px = int(parts[1]), parts[4]
x, y = int(sys.argv[2]), int(sys.argv[3])
r, g, b = px[(y * w + x) * 3:(y * w + x) * 3 + 3]
want = {"black": (0, 0, 0), "red": (1, 0, 0), "green": (0, 1, 0), "blue": (0, 0, 1), "yellow": (1, 1, 0),
        "cyan": (0, 1, 1), "magenta": (1, 0, 1), "white": (1, 1, 1)}[sys.argv[4]]
ok = all((c > 200) if on else (c < 40) for c, on in zip((r, g, b), want))
if not ok:
    print(f"    ({x},{y}) 是 {r},{g},{b}，要 {sys.argv[4]}", file=sys.stderr)
sys.exit(0 if ok else 1)
PY
}
# 几个点一起看：looks 图 "x y 颜色" "x y 颜色" …
looks() { local f=$1 p; shift; for p in "$@"; do look "$f" $p || return 1; done; }
# 下半白块的中心 x，没有是空的。
box_x() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, h, px = int(parts[1]), int(parts[2]), parts[4]
xs = [x for y in range(h // 2, h) for x in range(w) if min(px[(y * w + x) * 3:(y * w + x) * 3 + 3]) > 200]
if len(xs) > 100:
    print(sum(xs) // len(xs))
PY
}

echo "== 屏 720×480"
boot 720x480
check "开机" wait_for "type a sentence" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
! clean | grep "cannot start color" >/dev/null; check "color 起来了" test $? -eq 0
curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d '{"app":"color"}' "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/full"
sleep 2
shot a
check "不放大，左右各 40 个黑点" looks a "39 0 black" "39 479 black" "680 0 black" "680 479 black"
check "左上角红、右下角蓝，旁边一个点就是下一个像素" looks a "40 0 red" "679 479 blue" "678 479 black"
check "上半八条色带" looks a "80 100 red" "160 100 green" "240 100 blue" "320 100 yellow" "400 100 cyan" "480 100 magenta" "560 100 white"
check "下半黑底" look a 60 300 black
x0=$(box_x a)
mon "sendkey right 1000"
sleep 1
shot b
x1=$(box_x b)
check "按住右键，白块往右挪（${x0:-?} → ${x1:-?}）" test -n "$x0" -a -n "$x1" -a "${x1:-0}" -gt $(( ${x0:-0} + 100 ))
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
quit

echo "== 屏 480×320"
boot 480x320
check "开机" wait_for "type a sentence" 150
check "color 起不来，日志说清原因" wait_for "cannot start color, skipped: cannot install color: it needs a 640×480 screen (frame in the manifest), this screen is 480×320" 3
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
quit
if [ -z "$fail" ]; then echo "== 真彩画面在 QEMU 里对上了（截图在 ${SHOTS}）"; else echo "== 有一项没过，看 $LOG 和 $SHOTS"; exit 1; fi
