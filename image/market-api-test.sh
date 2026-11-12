#!/usr/bin/env bash
# 集市从头到尾（ADR 0037 第 4 步）：Mac 上起真的服务端（vibeplay-api 的 wrangler dev，本地的 D1、R2），
# 用 vibeplay publish 发一个新游戏；QEMU 里的掌机从 10.0.2.2 拉列表、装上、打开，屏上是这个游戏。
#
# 要先有：
#   - 出过集市的镜像：QING_MARKET_URL=http://10.0.2.2:8790 PRODUCT=vibeplay MACHINE=game ARCH=arm64 image/docker/build.sh
#   - 服务端的仓库（second-state/vibeplay-api），npm install 过：VIBEPLAY_API，默认 ~/workspace/vibeplay-api
#   - SDK（second-state/vibeplay-sdk）编过的 vibeplay：VIBEPLAY_SDK，默认 ~/workspace/vibeplay-sdk
#
#   image/market-api-test.sh                 # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
PORT=8790
OUT=image/out/unoq
KEY=$PWD/image/out/market-test.pem
API=${VIBEPLAY_API:-$HOME/workspace/vibeplay-api}
SDK=${VIBEPLAY_SDK:-$HOME/workspace/vibeplay-sdk}
VP=$SDK/target/debug/vibeplay
grep -q "^url *= *\"http://10.0.2.2:$PORT\"" "$OUT/rootfs/etc/qing.toml" 2>/dev/null \
  || { echo "镜像里没有假集市的地址：先 QING_MARKET_URL=http://10.0.2.2:$PORT PRODUCT=vibeplay MACHINE=game ARCH=arm64 image/docker/build.sh"; exit 1; }
[ -f "$KEY" ] || { echo "没有 ${KEY}：出镜像时会生成"; exit 1; }
[ -d "$API/node_modules" ] || { echo "没有 $API/node_modules：先在服务端的仓库 npm install（或者设 VIBEPLAY_API）"; exit 1; }
(cd "$SDK" && cargo build -q -p vibeplay-cli) || { echo "SDK 编不过：$SDK"; exit 1; }

LOG=$OUT/market-api.log
SHOTS=$OUT/market-api-shots
STATE=$OUT/market-api-state.img
MON=$OUT/market-api-monitor.sock
FIFO=$OUT/market-api.fifo
TMP=$(mktemp -d)

echo "== 起服务端（本地的 D1、R2，测试钥匙签列表）"
DB=(--local --persist-to "$TMP/state")
(cd "$API" && npx wrangler d1 migrations apply vibeplay-market "${DB[@]}" >/dev/null 2>&1) || { echo "D1 建不了表"; exit 1; }
TOKEN=vp_$(openssl rand -hex 32)
HASH=$(printf %s "$TOKEN" | shasum -a 256 | cut -d' ' -f1)
(cd "$API" && npx wrangler d1 execute vibeplay-market "${DB[@]}" --command "INSERT INTO authors VALUES (7, 'tester', 'now'); INSERT INTO tokens VALUES ('$HASH', 7, 'now');" >/dev/null 2>&1)
(cd "$API" && exec npx wrangler dev --port "$PORT" --ip 127.0.0.1 --persist-to "$TMP/state" --var "MARKET_KEY:$(tr -d '\n' < "$KEY")" > "$TMP/wrangler.log" 2>&1) & W=$!
for _ in $(seq 60); do curl -s "http://127.0.0.1:$PORT/list.json" >/dev/null && break; sleep 1; done

echo "== 用 SDK 起一个新游戏，发到集市"
export XDG_CONFIG_HOME=$TMP/config
mkdir -p "$XDG_CONFIG_HOME/vibeplay"
printf '{"market":"http://127.0.0.1:%s","token":"%s","login":"tester","agreed":true}' "$PORT" "$TOKEN" > "$XDG_CONFIG_HOME/vibeplay/market.json"
"$VP" new "$TMP/starrun" --title "Star Run" --sdk "$SDK" >/dev/null || exit 1
sed -i '' 's/^description *= *""/description = "Run and catch the stars."/' "$TMP/starrun/app.toml"
"$VP" publish "$TMP/starrun" || { echo "发不上去"; kill $W; exit 1; }
"$VP" shot "$TMP/starrun" --frames 90 --scale 3 --out "$TMP/want.png" >/dev/null || exit 1

STATE_DIR=$(mktemp -d)
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $W 2>/dev/null; exec 3>&-; rm -rf "$FIFO" "$STATE" "$TMP"' EXIT

clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { for k in "$@"; do mon "sendkey $k"; sleep 0.5; done; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 屏上最多的颜色和 vibeplay shot 截的这个游戏的一样：开的是它。
looks_like_game() {
  python3 -I - "$SHOTS/$1.ppm" "$TMP/want.png" <<'PY'
import sys, zlib, struct, collections, re
d = open(sys.argv[1], "rb").read()
# 头之后只有一个空白字符；用 split() 会把开头像空白的像素也吃掉。
m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+\d+\s", d)
w, h, px = int(m[1]), int(m[2]), d[m.end():]
screen = collections.Counter(px[i:i + 3] for i in range(0, w * h * 3, 3 * 7)).most_common(1)[0][0]
png = open(sys.argv[2], "rb").read()
pos, idat, W = 8, b"", 0
while pos < len(png):
    n, t = struct.unpack(">I4s", png[pos:pos + 8])
    if t == b"IHDR": W = struct.unpack(">I", png[pos + 8:pos + 12])[0]
    if t == b"IDAT": idat += png[pos + 8:pos + 8 + n]
    pos += 12 + n
raw = zlib.decompress(idat)
row = 1 + W * 3
# 第一行去掉 PNG 的滤波（第一行上面没有行：Up 等于原样，Paeth 等于 Sub）。底色在第一行。
f, first = raw[0], bytearray(raw[1:row])
for i in range(3, len(first)):
    if f in (1, 4): first[i] = (first[i] + first[i - 3]) & 255
    elif f == 3: first[i] = (first[i] + first[i - 3] // 2) & 255
first = bytes(first)
want = collections.Counter(first[i:i + 3] for i in range(0, W * 3, 3)).most_common(1)[0][0]
print("屏上最多的颜色", screen.hex(), "游戏的底色", want.hex())
sys.exit(0 if all(abs(a - b) <= 8 for a, b in zip(screen, want)) else 1)
PY
}
open_market() { key z z z; key down up up x; sleep 3; }

check "开机" wait_for "它在等你说话" 150
open_market
shot 1-list
key x; sleep 1; shot 2-detail
key x
check "装上 SDK 发的 starrun（从 .wasm 编）" wait_for "\[market\] 装了 starrun 0.1.0，作者 tester" 90
open_market
key x; sleep 1; key x; sleep 3
shot 3-open
check "从集市开 starrun，屏上是它的画面" looks_like_game 3-open

echo
if [ -n "$fail" ]; then echo "有没过的。日志：${LOG}，截图：${SHOTS}，服务端：${TMP}/wrangler.log"; trap 'kill $Q $W 2>/dev/null; exec 3>&-; rm -rf "$FIFO" "$STATE"' EXIT; exit 1; fi
echo "都过了。"
