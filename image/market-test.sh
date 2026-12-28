#!/usr/bin/env bash
# 集市在 QEMU 里（ADR 0037、0038、0039）：Mac 上起一个假集市（一个小 HTTP 服务，测试钥匙签的列表），
# 掌机从 10.0.2.2 拉。键盘当按键，走一遍：
#   签名错的列表不收；浏览、装一个不要权限的（包里的 .cwasm 是坏的，设备从 .wasm 编）；
#   要权限的不按 A 不装、按了才装；sha256 不对的、带人格的不装；
#   出新版后不加权限的自动更新，加了权限的不自动装；旧的列表重放回来不收；
#   停用单上的停掉，从停用单上去掉再起来；卸掉；
#   关了 app 自动更新（ADR 0080 第 6 条）：出了新版不自己装，停用单照样管用。
#
#   QING_MARKET_URL=http://10.0.2.2:8790 MACHINE=handheld ARCH=arm64 image/docker/build.sh
#   image/market-test.sh                     # 约五分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
PORT=8790
OUT=image/out/unoq
KEY=image/out/market-test.pem
grep -q "^url *= *\"http://10.0.2.2:$PORT\"" "$OUT/rootfs/etc/qing.toml" 2>/dev/null \
  || { echo "镜像里没有假集市的地址：先 QING_MARKET_URL=http://10.0.2.2:$PORT MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
[ -f "$KEY" ] || { echo "没有 ${KEY}：出镜像时会生成"; exit 1; }
LOG=$OUT/market.log
SHOTS=$OUT/market-shots
STATE=$OUT/market-state.img
MON=$OUT/market-monitor.sock
FIFO=$OUT/market.fifo
WEB=$(mktemp -d)

echo "== 编测试用的整屏 app（block 的 wasm）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
WASM=target/wasm32-unknown-unknown/release/full_block.wasm
gen() { rm -rf "$WEB"/*; python3 -I image/market-list.py "$KEY" "$WASM" "$WEB" "$@" || exit 1; }

STATE_DIR=$(mktemp -d)
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
python3 -m http.server -d "$WEB" --bind 127.0.0.1 "$PORT" >/dev/null 2>&1 & H=$!
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $H 2>/dev/null; exec 3>&-; rm -rf "$FIFO" "$STATE" "$WEB"' EXIT

clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { for k in "$@"; do mon "sendkey $k"; sleep 0.5; done; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
no() { ! clean | grep -q -- "$1"; }
# 等「$1」出现到第 $2 次，最多 $3 秒。
wait_count() {
  for _ in $(seq "$3"); do [ "$(clean | grep -c -- "$1")" -ge "$2" ] && return 0; sleep 1; done
  return 1
}
# 屏上最多的颜色是不是 block 的底色（深蓝），和 image/game-test.sh 一样。
mostly_game() {
  python3 -I - "$SHOTS/$1.ppm" <<'PY'
import sys, re
d = open(sys.argv[1], "rb").read()
# 头之后只有一个空白字符；用 split() 会把开头像空白的像素也吃掉。
m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+\d+\s", d)
w, h, px = int(m[1]), int(m[2]), d[m.end():]
bg = sum(1 for i in range(0, w * h * 3, 30) if abs(px[i] - 0x10) <= 2 and abs(px[i + 1] - 0x18) <= 2 and abs(px[i + 2] - 0x30) <= 2)
sys.exit(0 if bg > w * h // 10 * 0.5 else 1)
PY
}

# 回家，再进集市：每次进集市都拉一份新列表。
# 家上十字键第一下选中第一格，往上绕到最后一个按钮「设置」，再往上是最后一格「集市」。
# 进了集市，选中框在第一格上；进了详情、权限页，选中框在「安装」上。
open_market() {
  key z z z
  key down up up x; sleep 3
}

check "开机" wait_for "type a sentence" 150

echo "== 签名错的列表"
gen 1 plain:1.0.0 --bad-sig
open_market
shot 1-market
check "签名错的列表不收" wait_for "the signature of the market list is wrong" 20

echo "== 正常的列表：装一个不要权限的"
gen 2 plain:1.0.0 'nearby:1.0.0:listen = 9100' 'persona:1.0.0:[[agent]]\nname = "p"' badsha:1.0.0 --bad-sha badsha
open_market
shot 2-list
key x; sleep 1               # 第一格：plain → 详情
shot 2-detail
key x; sleep 8               # 安装
check "装上 plain（从 .wasm 编，包里的 .cwasm 是坏的）" wait_for "\[market\] installed plain 1.0.0" 60

echo "== 要权限的：不按 A 不装"
open_market
key right x; sleep 1         # 第二格：nearby → 详情
key x; sleep 1               # 安装 → 列出要的权限
shot 3-access
key z; sleep 2               # B：不装，回详情
check "没按 A，nearby 没装" no "\[market\] installed nearby"
key x; sleep 1; shot 3-access2; key x; sleep 8   # 再按安装，权限页上按 A
check "按了 A，nearby 装上" wait_for "\[market\] installed nearby 1.0.0" 60

echo "== 不收的包"
open_market
key right right x; sleep 1; key x; sleep 3    # 第三格：persona
check "带人格的不装" wait_for "has a persona: the market refuses it" 30
open_market
key right right right x; sleep 1; key x; sleep 1; key x; sleep 5   # 第三格往右是「>」翻页，第二页第一格是 badsha
check "sha256 不对的不装" wait_for "the sha256 of the package does not match the list" 30

echo "== 新版：不加权限的自动装，加了权限的不自动装"
gen 3 plain:1.1.0 'nearby:1.1.0:listen = 9100\nmdns = "_t._tcp"'
open_market
check "plain 自动更新到 1.1.0" wait_for "\[market\] installed plain 1.1.0" 60
sleep 3
check "nearby 1.1.0 多要了权限，不自动装" no "\[market\] installed nearby 1.1.0"

echo "== 旧的列表重放回来"
gen 2 plain:1.0.0
open_market
check "seq 旧的列表不收" wait_for "older than the last one 3" 20

echo "== 停用单"
gen 4 plain:1.1.0 --stop plain
open_market
check "停用单上的 plain 停了" wait_for "plain is on the stop list: stopped" 20
gen 5 plain:1.1.0
open_market
check "从停用单上去掉，plain 起来了" wait_for "plain is not on the stop list any more: started" 20

echo "== 开、卸"
open_market
key x; sleep 1               # 第一格 plain → 详情；装着、是最新的，选中框在「开」上
key x; sleep 3
shot 8-open
check "从集市开 plain，屏上是它的画面" mostly_game 8-open
key esc z; sleep 1           # 菜单键叠上菜单层，B 退出
open_market
key left left left x; sleep 1     # 选中框从第一格往左是「网站」「附近」「已装的」
shot 8-installed
key right x; sleep 2         # 第一行 nearby：开、卸载（最后那份列表里没有它，没有「更新」）
check "卸了 nearby" wait_for "\[market\] removed nearby" 10

echo "== 关了 app 自动更新：新版不自己装，停用单照样管用"
key z z z
key down up x; sleep 0.5     # 家上往上绕到「设置」
key down x; sleep 1          # 设置首页第一项「系统」
# 系统页第一页往下五格是「下一页」；第二页第一行是「app 自动更新」（这个镜像没有 [update]，没有系统升级那两行）。
key down down down down down x; sleep 1
key down x; sleep 1
shot 10-auto-off
gen 7 plain:1.2.0 --stop plain
open_market
check "关着自动更新，停用单照样停了 plain" wait_count "plain is on the stop list: stopped" 2 20
gen 8 plain:1.2.0
open_market
check "从停用单上去掉，plain 起来了（收到了有 1.2.0 的列表）" wait_count "plain is not on the stop list any more: started" 2 20
sleep 10
check "关着自动更新，plain 1.2.0 没自己装" no "\[market\] installed plain 1.2.0"

shot 9-end
echo
if [ -n "$fail" ]; then echo "有没过的。日志：${LOG}，截图：${SHOTS}"; exit 1; fi
echo "都过了。"
