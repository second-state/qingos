#!/usr/bin/env bash
# 常开 app（ADR 0065）在 QEMU 里：参考机型 handheld 加产品配置 always（常开 app 是 block）。要对上：
#   开机进 block 的画面，不停在家；菜单键（Esc）不叠菜单层，还是 block；按键照常给 block（右键方块往右走）。
# block 是 crates/full-block，不进镜像：这里编好放进状态盘的 /var/qing/apps。
#
#   MACHINE=handheld PRODUCT=always ARCH=arm64 image/docker/build.sh   # 先出镜像
#   image/always-test.sh                                               # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[screen.always\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是常开 app 的镜像：先 MACHINE=handheld PRODUCT=always ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/always.log
SHOTS=$OUT/always-shots
STATE=$OUT/always-state.img
MON=$OUT/always-monitor.sock
FIFO=$OUT/always.fifo

echo "== 编 block（wasm，再编成 arm64 的本机码）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/block/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/full-block/app.toml "$STATE_DIR/apps/block/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_block.wasm "$STATE_DIR/apps/block/.native/block.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 屏上最多的颜色是不是 block 的底色（深蓝）。画到屏上时每个通道会小 1。
mostly_game() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, h, px = int(parts[1]), int(parts[2]), parts[4]
bg = sum(1 for i in range(0, w * h * 3, 30) if abs(px[i] - 0x10) <= 2 and abs(px[i + 1] - 0x18) <= 2 and abs(px[i + 2] - 0x30) <= 2)
sys.exit(0 if bg > w * h // 10 * 0.5 else 1)
PY
}
# 屏上黄色方块的中心 x，没有就是空的。
block_x() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, h, px = int(parts[1]), int(parts[2]), parts[4]
xs = n = 0
for i in range(0, w * h * 3, 3 * 2):
    if px[i] > 200 and px[i + 1] > 170 and px[i + 2] < 60:
        xs += (i // 3) % w; n += 1
if n > 100:
    print(xs // n)
PY
}

check "开机" wait_for "type a sentence" 150
check "进常开 app" wait_for "opened the always-on app block" 60
sleep 2
shot 1-boot
check "屏上是 block 的画面，不是家" mostly_game 1-boot
mon "sendkey esc"; sleep 1
shot 2-menu
check "菜单键不叠菜单层，还是 block" mostly_game 2-menu
x0=$(block_x 2-menu)
mon "sendkey right 1000"; sleep 1
shot 3-right
x1=$(block_x 3-right)
echo "  方块的 x：${x0:-没有} → ${x1:-没有}"
check "按键照常给 block：右键方块往右走" test -n "$x0" -a -n "$x1" -a "${x1:-0}" -gt "${x0:-0}"
[ -z "$fail" ] && echo "== 全过" || { echo "== 有没过的，日志在 $LOG，截图在 $SHOTS"; exit 1; }
