#!/usr/bin/env bash
# 整屏 app 在 QEMU 里跑（ADR 0030 第 1 步）：键盘当游戏键，屏上看画面，said.wav 里听声音。要对上：
#   运行时找到键盘（「按键状态」）；控制台开 block，屏上是它的画面（放大、居中、四周黑边）；
#   按住右键方块往右走；按 X（A 键）喇叭里有 880 Hz；Esc 叠上菜单层、游戏停下；B 退出。
# block 是 crates/qgame/block，不进镜像：这里编好放进状态盘的 /var/qing/apps。
#
#   ARCH=arm64 image/docker/build.sh   # 先出镜像（桌屏的机型就行，要有屏）
#   image/game-test.sh                 # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
[ -f "$OUT/rootfs/etc/qing.toml" ] || { echo "没有 image/out/unoq：先 ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/game.log
SAID=$OUT/game-said.wav
SHOTS=$OUT/game-shots
STATE=$OUT/game-state.img
MON=$OUT/game-monitor.sock
FIFO=$OUT/game.fifo
CON=http://127.0.0.1:${QING_CONSOLE_PORT:-8080}

echo "== 编 block（wasm，再编成 arm64 的本机码）"
cargo build --release --quiet --target wasm32-unknown-unknown -p qgame-block || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/block/bin"
cp crates/qgame/block/app.toml "$STATE_DIR/apps/block/"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/qgame_block.wasm "$STATE_DIR/apps/block/bin/block.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO" "$MON" "$SAID"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
code() { clean | grep -o '口令 [0-9]\{4\}' | head -1 | cut -d' ' -f2; }

# 第一次开机：arm64 的镜像用板子的配置，音箱指着板载声卡，QEMU 里没有。从控制台换成 QEMU 的声卡，重启生效。
echo "== 第一次开机：音箱换成 QEMU 的声卡"
( QING_STATE=$STATE QING_DEV=1 QING_MONITOR=$MON ARCH=arm64 timeout 200 image/run.sh < /dev/null > "$LOG" 2>&1 ) & Q=$!
wait_for "它在等你说话" 150 || { echo "  FAIL 第一次开机没起来，看 $LOG"; kill $Q; exit 1; }
curl -s -m 5 -H "X-Qing-Code: $(code)" -X POST -d '{"alsa":"auto","capture":"auto","mixer":[]}' "$CON/api/audio" | grep -q '"ok":true' || echo "  FAIL 换声卡"
curl -s -m 5 -H "X-Qing-Code: $(code)" -X POST "$CON/api/reboot" >/dev/null
wait $Q 2>/dev/null
rm -f "$MON"
echo "== 第二次开机：开 block"
( QING_STATE=$STATE QING_DEV=1 QING_MONITOR=$MON QING_SAID=$SAID ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 屏上黄色方块的中心（x y），没有就是空的。
block_at() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, h, px = int(parts[1]), int(parts[2]), parts[4]
xs = ys = n = 0
for i in range(0, w * h * 3, 3 * 2):
    r, g, b = px[i], px[i + 1], px[i + 2]
    if r > 200 and g > 170 and b < 60:
        p = i // 3
        xs += p % w; ys += p // w; n += 1
if n > 100:
    print(xs // n, ys // n)
PY
}
# 屏上最多的颜色是不是 block 的底色（深蓝）。
mostly_game() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
d = open(sys.argv[1], "rb").read()
parts = d.split(maxsplit=4)
w, h, px = int(parts[1]), int(parts[2]), parts[4]
# 画到屏上时每个通道会小 1（blit 调亮度的取整）。
bg = sum(1 for i in range(0, w * h * 3, 30) if abs(px[i] - 0x10) <= 2 and abs(px[i + 1] - 0x18) <= 2 and abs(px[i + 2] - 0x30) <= 2)
sys.exit(0 if bg > w * h // 10 * 0.5 else 1)
PY
}

check "开机" wait_for "它在等你说话" 150
check "运行时找到键盘" wait_for "按键状态 /dev/input" 1
code=$(code)
curl -s -m 5 -H "X-Qing-Code: $code" -X POST -d '{"app":"block"}' "$CON/api/full" | grep -q '"ok":true'
check "控制台开了 block" test $? -eq 0
sleep 2
shot 1-open
check "屏上是 block 的画面" mostly_game 1-open
read -r x1 _ <<<"$(block_at 1-open)"
check "看得到方块（x=${x1:-无}）" test -n "${x1:-}"

mon "sendkey right 1000"; sleep 1
shot 2-right
read -r x2 _ <<<"$(block_at 2-right)"
check "按住右键，方块往右走（${x1:-?} → ${x2:-?}）" test "${x2:-0}" -gt "$(( ${x1:-0} + 100 ))"

before=$(stat -f %z "$SAID" 2>/dev/null || stat -c %s "$SAID")
mon "sendkey x 200"; sleep 1.5
python3 -I - "$SAID" "$before" <<'PY'
import struct, sys
d = open(sys.argv[1], "rb").read()
start = max(44, int(sys.argv[2]))
start -= (start - 44) % 4
# QEMU 的 wav 后端：44.1 kHz、双声道、16 位。只看按键以后写进来的。
s = [struct.unpack_from("<h", d, i)[0] for i in range(start, len(d) - 3, 4)]
loud = [v for v in s if abs(v) > 1500]
cross = sum(1 for a, b in zip(s, s[1:]) if (a < 0) != (b < 0) and abs(a - b) > 1500)
secs = len(loud) / 44100
hz = cross / 2 / secs if secs else 0
print(f"  响了 {secs:.2f} 秒，约 {hz:.0f} Hz")
sys.exit(0 if 0.05 < secs < 0.5 and 700 < hz < 1100 else 1)
PY
check "按 A，喇叭里有 880 Hz" test $? -eq 0

mon "sendkey esc"; sleep 1
shot 3-menu
! mostly_game 3-menu; check "按菜单键，叠上菜单层" test $? -eq 0
read -r x3 _ <<<"$(block_at 3-menu)"
mon "sendkey right 1000"; sleep 0.5
mon "sendkey x"; sleep 1   # 菜单层上 A 是接着玩
shot 4-resume
read -r x4 _ <<<"$(block_at 4-resume)"
check "菜单层叠着时游戏停着，右键不算（${x2:-?} → ${x4:-?}）" test "${x4:-0}" -le "$(( ${x2:-0} + 10 ))"
mon "sendkey esc"; sleep 0.5
mon "sendkey z"; sleep 1   # 菜单层上 B 是退出
shot 5-exit
! mostly_game 5-exit; check "按 B 退出，回到系统的页" test $? -eq 0
clean | grep -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== 整屏 app 在 QEMU 里走通了（截图在 ${SHOTS}）"; else echo "== 有一项没过，看 $LOG 和 $SHOTS"; exit 1; fi
