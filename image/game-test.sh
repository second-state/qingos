#!/usr/bin/env bash
# 参考机型 handheld 在 QEMU 里（ADR 0030、0031）：没有触摸，键盘当按键，屏上看画面，said.wav 里听声音。要对上：
#   开机到家，家上只列整屏 app；设置的系统页用十字键翻页；按十字键出选中框，选到 block 按 A 开；屏上是它的画面（放大、居中）；
#   按住右键方块往右走；按 X（A 键）喇叭里有 880 Hz；Esc 叠上菜单层、游戏停下；
#   Esc+X 截图，音量键调音量，Esc+下调亮度；菜单层上存档、读档；
#   block 开着按电源键关机，关之前替它存一份；同一块状态盘再开机，开 block 先问接着玩，选了方块回到关机时的地方；
#   合上盖子屏黑、按键不算，打开接着玩（ADR 0030 第 22 条）；
#   B 退出回家；再选第一款游戏开；电量低到关机线（在充电不算），替它存一份再关机（ADR 0030 第 20 条）。
# block 是 crates/full-block，不进镜像：这里编好放进状态盘的 /var/qing/apps，排在镜像预装的整屏 app 后面。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   （像素主题：前面加 VibePlay 的产品，PRODUCT=../vibeplay/product）
#   image/game-test.sh                              # 约四分钟（开两次机）
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^home *= *"full"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/game.log
SAID=$OUT/game-said.wav
SHOTS=$OUT/game-shots
STATE=$OUT/game-state.img
MON=$OUT/game-monitor.sock
FIFO=$OUT/game.fifo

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

rm -f "$FIFO" "$MON" "$SAID"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
# 开机：同一块状态盘，日志写到 $LOG。
boot() {
  rm -f "$MON"
  ( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_SAID=$SAID QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
}
boot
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
# 选中框：第二张比第一张多出两百个以上强调色的点。强调色是默认主题的蓝 #0071e3，或者像素主题（VibePlay 的产品）的黄 #FFD23F。
# 「开」字本身也是强调色，所以要比。
more_focus() {
  python3 -I - "$SHOTS/$1.ppm" "$SHOTS/$2.ppm" <<'PY'
import sys
def near(p, c):
    return all(abs(a - b) <= 24 for a, b in zip(p, c))
def blue(f):
    px = open(f, "rb").read().split(maxsplit=4)[4]
    return sum(1 for i in range(0, len(px) - 2, 3) if near(px[i:i + 3], (0x00, 0x71, 0xE3)) or near(px[i:i + 3], (0xFF, 0xD2, 0x3F)))
a, b = blue(sys.argv[1]), blue(sys.argv[2])
print(f"  强调色的点 {a} → {b}")
sys.exit(0 if b - a > 200 else 1)
PY
}
# 两张截图有一成以上的点不一样：换了一屏。只差一个钟的两张家差千分之一。
# 像素主题的家和样板游戏的底色都是深紫，所以差 12 就算不一样。
differs() {
  python3 -I - "$SHOTS/$1.ppm" "$SHOTS/$2.ppm" <<'PY'
import sys
a, b = (open(f, "rb").read().split(maxsplit=4)[4] for f in sys.argv[1:3])
n = sum(1 for i in range(0, min(len(a), len(b)), 30) if abs(a[i] - b[i]) > 12)
print(f"  {n * 100 // (len(a) // 30)}% 的点不一样")
sys.exit(0 if n > len(a) // 30 // 10 else 1)
PY
}
# 同一页翻了一页：页头（屏的上面三成，返回键和页名）一样，下面有百分之二以上的点不一样。
paged() {
  python3 -I - "$SHOTS/$1.ppm" "$SHOTS/$2.ppm" <<'PY'
import sys
fa, fb = (open(f, "rb").read().split(maxsplit=4) for f in sys.argv[1:3])
w, h, a, b = int(fa[1]), int(fa[2]), fa[4], fb[4]
def diff(y0, y1):
    n = sum(1 for i in range(y0 * w * 3, y1 * w * 3, 3) if abs(a[i] - b[i]) > 12)
    return n * 1000 // ((y1 - y0) * w)
# 页头只取上 20%（时间、标题）：翻到第二页，卡片顶上多出「往上翻」，在 25% 左右。
top, low = diff(0, h * 2 // 10), diff(h * 4 // 10, h)
print(f"  页头 {top}‰、下面 {low}‰ 的点不一样")
sys.exit(0 if top <= 5 and low > 20 else 1)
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

# block 在家里排第几个：镜像预装的整屏 app 数加一。
BLOCK_AT=$(( $(grep -l '^screen *= *"full"' "$OUT"/rootfs/apps/*/app.toml | wc -l) + 1 ))

check "开机" wait_for "type a sentence" 150
check "运行时找到键盘" wait_for "key state /dev/input" 1
# 和真机一样没有触摸（QING_TOUCH=0），屏上的提示写「按」不写「点」。
! clean | grep "touch /dev/input" >/dev/null; check "没有触摸设备" test $? -eq 0
sleep 2
shot 0-home
! mostly_game 0-home; check "开机到家，不是游戏的画面" test $? -eq 0
# 设置的列表十字键翻页（没有触摸，ADR 0031）：家上往上选到「设置」，进系统页，选「往下翻」按 A。
mon "sendkey down"; sleep 0.4; mon "sendkey up"; sleep 0.4; mon "sendkey x"; sleep 1   # 第一行 → 「设置」
mon "sendkey down"; sleep 0.4; mon "sendkey x"; sleep 1                               # 「系统」
shot 0-sys1
for _ in 1 2 3; do mon "sendkey down"; sleep 0.4; done; mon "sendkey x"; sleep 1     # 第一行是语言的两个按钮，第三下选中「往下翻」
shot 0-sys2
check "系统页按「往下翻」，还在系统页，换了下面几行" paged 0-sys1 0-sys2
mon "sendkey z"; sleep 0.5; mon "sendkey z"; sleep 1                                  # B 回设置，再 B 回家
# 第一下出选中框（第一个按钮），再往下到 block：它排在镜像预装的整屏 app 后面。
for _ in $(seq "$BLOCK_AT"); do mon "sendkey down"; sleep 0.4; done
sleep 0.5
shot 0-focus
check "按十字键出选中框" more_focus 0-home 0-focus
mon "sendkey x"; sleep 2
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
# 截图键：按住菜单键再按 A，存下这一帧（ADR 0030 第 22 条）。组合过的菜单键不叠菜单层。
mon "sendkey esc-x"; sleep 1
check "菜单键加 A，存下截图" wait_for "screenshot /var/qing/shots/block-" 3
# 音量键、菜单键加下：归系统，不停游戏。亮度调回来，后面看颜色的检查才对。
mon "sendkey volumedown"; sleep 0.5
check "按音量键，运行时调小音量" wait_for "volume → 90" 3
mon "sendkey esc-down"; sleep 0.5
check "菜单键加下，亮度调暗" wait_for "brightness → 90%" 3
mon "sendkey esc-up"; sleep 0.5
# 随时存档（ADR 0030 第 20 条）：菜单层上十字键选「存档」，存进格子 1，接着玩往右走一段，再读格子 1，方块回到存档时的地方。
shot 4s-saved
read -r xs _ <<<"$(block_at 4s-saved)"
mon "sendkey esc"; sleep 0.5
for _ in 1 2; do mon "sendkey down"; sleep 0.3; done   # 接着玩 → 存档
mon "sendkey x"; sleep 0.5                             # 进存档那页，选中框在格子 1
mon "sendkey x"; sleep 1                               # 存
check "存进格子 1" wait_for "saved /var/qing/saves/block/1.sav" 3
mon "sendkey x"; sleep 0.5                             # 回到菜单层，没有选中框：A 接着玩
mon "sendkey right 800"; sleep 1
shot 4m-moved
read -r xm _ <<<"$(block_at 4m-moved)"
mon "sendkey esc"; sleep 0.5
for _ in 1 2 3; do mon "sendkey down"; sleep 0.3; done # 接着玩 → 存档 → 读档
mon "sendkey x"; sleep 0.5
mon "sendkey x"; sleep 1.5                             # 读格子 1，读好了接着玩
check "读了格子 1" wait_for "loaded /var/qing/saves/block/1.sav" 3
shot 4l-loaded
read -r xl _ <<<"$(block_at 4l-loaded)"
check "读档以后方块回到存档时的地方（${xs:-?} → ${xm:-?} → ${xl:-?}）" test "${xm:-0}" -gt "$(( ${xs:-0} + 50 ))" -a "$(( ${xl:-0} - ${xs:-0} ))" -le 10 -a "$(( ${xs:-0} - ${xl:-0} ))" -le 10
# 合盖停，开盖接着（ADR 0030 第 22 条）。QEMU 没有盖子：开发者模式的控制台 /api/lid 替它报。
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
lid() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "{\"closed\":$1}" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/lid"; }
# 屏上九成五以上的点三个通道都小于 8：黑了。
is_dark() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys
px = open(sys.argv[1], "rb").read().split(maxsplit=4)[4]
n = len(px) // 30
dark = sum(1 for i in range(0, n * 30, 30) if max(px[i:i + 3]) < 8)
sys.exit(0 if dark > n * 0.95 else 1)
PY
}
shot 4l-before
read -r xb _ <<<"$(block_at 4l-before)"
lid true; sleep 1
shot 4l-closed
check "合上盖子，屏黑了" is_dark 4l-closed
check "运行时说盖子合上了" wait_for "lid closed" 3
mon "sendkey right 800"; sleep 1
lid false; sleep 1
shot 4l-open
check "打开盖子，接着是 block" mostly_game 4l-open
read -r xo _ <<<"$(block_at 4l-open)"
check "合着时按的右键不算（${xb:-?} → ${xo:-?}）" test -n "${xo:-}" -a "$(( ${xo:-0} - ${xb:-0} ))" -le 10 -a "$(( ${xb:-0} - ${xo:-0} ))" -le 10
# 关机前存档（ADR 0030 第 20 条）：block 开着按电源键，十字键选「关机」按 A。系统先存一份 auto.sav 再关。
check "运行时找到电源键" grep -q "power key /dev/input" <(clean)
mon "sendkey power"; sleep 1
shot 4p-ask
! mostly_game 4p-ask; check "block 开着按电源键，问关不关" test $? -eq 0
for _ in 1 2; do mon "sendkey down"; sleep 0.3; done   # 取消 → 关机
mon "sendkey x"
check "关机前替 block 存了一份" wait_for "saved before power off /var/qing/saves/block/auto.sav" 5
check "运行时说关机" wait_for "the runtime asks to power off" 20
for _ in $(seq 30); do kill -0 $Q 2>/dev/null || break; sleep 1; done
! kill -0 $Q 2>/dev/null; check "QEMU 自己退了（关机了）" test $? -eq 0
exec 3>&-
# 同一块状态盘再开机：开 block 先问接着玩，选中框在「接着玩」上，按 A 方块回到关机时的地方。
LOG=$OUT/game-2.log
boot
check "再开机" wait_for "type a sentence" 150
sleep 2
for _ in $(seq "$BLOCK_AT"); do mon "sendkey down"; sleep 0.4; done   # 到 block
mon "sendkey x"; sleep 1.5
shot 4r-ask
! mostly_game 4r-ask; check "开 block 先问接着玩" test $? -eq 0
mon "sendkey x"; sleep 1.5
check "接着玩，用掉那一份" wait_for "resumed /var/qing/saves/block/auto.sav" 3
shot 4r-resumed
read -r xr _ <<<"$(block_at 4r-resumed)"
check "方块回到关机时的地方，不在开头（开头 ${x1:-?}，关机时 ${xl:-?}，现在 ${xr:-?}）" test "${xl:-0}" -gt "$(( ${x1:-0} + 50 ))" -a "$(( ${xr:-0} - ${xl:-0} ))" -le 10 -a "$(( ${xl:-0} - ${xr:-0} ))" -le 10
mon "sendkey esc"; sleep 0.5
mon "sendkey z"; sleep 1   # 菜单层上 B 是退出
shot 5-exit
! mostly_game 5-exit; check "按 B 退出，回到家" test $? -eq 0
# 选中框还在 block 上：往上四下到第一款游戏，按 A 开。
for _ in 1 2 3 4; do mon "sendkey up"; sleep 0.4; done
mon "sendkey x"; sleep 3
shot 6-sample
check "选第一款游戏开，换了一屏" differs 5-exit 6-sample
# 没电前自动存（ADR 0030 第 20 条）。QEMU 没有电池：开发者模式的控制台 /api/battery 替它报。运行时十秒看一次电池。
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
battery() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "{\"percent\":$1,\"charging\":$2}" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/battery"; }
battery 2 true; sleep 12
! clean | grep -q "battery at the power-off level"; check "电量低但在充电，不关机" test $? -eq 0
battery 2 false
check "电量低到关机线，运行时说要关机" wait_for "battery at the power-off level, saving and powering off" 15
check "关机前替第一款游戏存了一份" wait_for "saved before power off /var/qing/saves/.*/auto.sav" 5
for _ in $(seq 30); do kill -0 $Q 2>/dev/null || break; sleep 1; done
! kill -0 $Q 2>/dev/null; check "QEMU 自己退了（关机了）" test $? -eq 0
exec 3>&-
cat "$OUT/game.log" "$LOG" | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
if [ -z "$fail" ]; then echo "== 整屏 app 在 QEMU 里走通了（截图在 ${SHOTS}）"; else echo "== 有一项没过，看 $OUT/game.log、$LOG 和 $SHOTS"; exit 1; fi
