#!/usr/bin/env bash
# 附近的掌机互相装（ADR 0043），在 QEMU 里两头都验。QEMU 的用户网络不过组播：附近的那台用控制台的 /api/nearby 手动加。
#   拿的这头：Mac 上起一个假集市（seq 1）和一台假掌机（7351 端口，seq 2 的列表）。
#     掌机开「附近」：收下假掌机更新的列表；列出 lent、fresh（ghost 不在列表里，不列）；
#     从假掌机装 lent；fresh 的包被换过，sha256 对不上，不装。
#   给的这头：掌机开着「附近」时，Mac 上 curl 7350 端口：apps 里有 lent，包的 sha256 和列表一样；
#     没装的、不是那四样的拿不到；回家以后端口关了。
#   人自己做的游戏（ADR 0087）：
#     拿的这头：假掌机的 own 里有 mycat 和 lent。mycat 的问话页写着没人审过，按 A 才装；
#       包换成要联网的以后再装，不装；lent 和这台集市装的同名，问话页上没有「安装」。
#     给的这头：状态盘上先放一个推送装的 made。own 里有它，包里没有记号和本机码；集市装的 lent 不在 own 里；从附近装的 mycat 在，接着往下给。
# 截图放在 image/out/unoq/nearby-shots/。
#
#   QING_MARKET_URL=http://10.0.2.2:8790 MACHINE=handheld ARCH=arm64 image/docker/build.sh
#   image/nearby-test.sh                     # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
PORT=8790
PEER_PORT=7351
SHARE_PORT=${NEARBY_PORT:-7350}
OUT=image/out/unoq
KEY=image/out/market-test.pem
grep -q "^url *= *\"http://10.0.2.2:$PORT\"" "$OUT/rootfs/etc/qing.toml" 2>/dev/null \
  || { echo "镜像里没有假集市的地址：先 QING_MARKET_URL=http://10.0.2.2:$PORT MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
[ -f "$KEY" ] || { echo "没有 ${KEY}：出镜像时会生成"; exit 1; }
LOG=$OUT/nearby.log
SHOTS=$OUT/nearby-shots
STATE=$OUT/nearby-state.img
MON=$OUT/nearby-monitor.sock
FIFO=$OUT/nearby.fifo
WEB=$(mktemp -d)
PEER=$(mktemp -d)

echo "== 编测试用的整屏 app（block 的 wasm），出假集市和假掌机"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
WASM=target/wasm32-unknown-unknown/release/full_block.wasm
python3 -I image/market-list.py "$KEY" "$WASM" "$WEB" 1 plain:1.0.0 || exit 1
python3 -I image/market-list.py "$KEY" "$WASM" "$PEER" 2 lent:1.0.0 fresh:1.0.0 || exit 1
# 人自己做的游戏的包：集市的列表里没有它们。mycat 一个不要权限，一个要联网（后面换上去）。
OWN=$(mktemp -d)
python3 -I image/market-list.py "$KEY" "$WASM" "$OWN/plain" 1 mycat:0.1.0 || exit 1
python3 -I image/market-list.py "$KEY" "$WASM" "$OWN/net" 1 'mycat:0.1.0:network = true' || exit 1
# 假掌机给的四样东西（ADR 0043 第 3 条）。fresh 的包换成 lent 的：sha256 对不上列表。
python3 -I - "$PEER" "$OWN" <<'PY' || exit 1
import json, shutil, sys
from pathlib import Path
d = Path(sys.argv[1]); n = d / "nearby"; (n / "pkg").mkdir(parents=True)
# 人自己做的（ADR 0087）：/nearby/own 是清单，/nearby/own/<名字> 是包。http.server 把 own 转到 own/，回里面的 index.html。
(n / "own").mkdir()
(n / "own/index.html").write_text(json.dumps([
    {"name": "mycat", "version": "0.1.0", "title": "My Cat", "title_zh": "我的猫"},
    {"name": "lent", "version": "9.9.9", "title": "Not The Market One"},
    {"name": "../bad", "version": "1", "title": "bad name"},
]))
shutil.copy(Path(sys.argv[2]) / "plain/pkg/mycat-0.1.0.qpk", n / "own/mycat")
shutil.copy(d / "pkg/lent-1.0.0.qpk", n / "own/lent")
shutil.copy(d / "list.json", n / "list.json"); shutil.copy(d / "list.json.sig", n / "list.json.sig")
apps = json.loads((d / "list.json").read_text())["apps"]
offers = [{"name": a["name"], "version": a["version"], "sha256": a["sha256"]} for a in apps]
offers.append({"name": "ghost", "version": "1.0.0", "sha256": "0" * 64})
(n / "apps").write_text(json.dumps(offers))
shutil.copy(d / "pkg/lent-1.0.0.qpk", n / "pkg/lent")   # 掌机之间的路径不带扩展名（ADR 0048）
shutil.copy(d / "pkg/lent-1.0.0.qpk", n / "pkg/fresh")
PY
LENT_SHA=$(python3 -I -c 'import json,sys; print([a["sha256"] for a in json.load(open(sys.argv[1]))["apps"] if a["name"]=="lent"][0])' "$PEER/list.json")

STATE_DIR=$(mktemp -d)
# 给的这头用：一个推送装的 made（目录里有 .from-push）。只查它给不给、包里有什么，不用它跑起来。
mkdir -p "$STATE_DIR/apps/made/bin" "$STATE_DIR/apps/made/.native"
printf '[app]\nname = "made"\ntitle = "Made Here"\nversion = "0.1.0"\ncommand = "bin/made.cwasm"\nscreen = "full"\nrate_hz = 60\nmemory_mb = 16\n' > "$STATE_DIR/apps/made/app.toml"
cp "$WASM" "$STATE_DIR/apps/made/bin/made.wasm"; : > "$STATE_DIR/apps/made/.from-push"; echo stale > "$STATE_DIR/apps/made/.native/made.cwasm"
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
python3 -m http.server -d "$WEB" --bind 127.0.0.1 "$PORT" >/dev/null 2>&1 & H=$!
python3 -m http.server -d "$PEER" --bind 127.0.0.1 "$PEER_PORT" >/dev/null 2>&1 & P=$!
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 \
  QING_FWD="tcp:127.0.0.1:$SHARE_PORT-:7350" image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $H $P 2>/dev/null; exec 3>&-; rm -rf "$FIFO" "$STATE" "$WEB" "$PEER" "$OWN"' EXIT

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
api() { curl -s -o /dev/null -H "X-Qing-Code: $code" -X POST -d "$2" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/$1"; }
share() { curl -s -m 5 -o "$1" -w '%{http_code}' "http://127.0.0.1:$SHARE_PORT/nearby/$2"; }

check "开机" wait_for "type a sentence\|password [0-9]\{6\}" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "手动加一台附近的掌机" api nearby "{\"addr\":\"10.0.2.2:$PEER_PORT\"}"

echo "== 拿的这头"
# 家上十字键第一下选中第一格，往上绕到「设置」，再往上是「集市」。进了集市选中框在第一格，往左是「网站」（ADR 0081），再往左是「附近」。
key down up up x; sleep 3
key left left x
check "开了「附近」：分享服务起来了" wait_for "\[nearby\] nearby handhelds can install from port 7350" 10
check "收下了假掌机更新的列表" wait_for "\[nearby\] accepted the market list of 10.0.2.2:$PEER_PORT, seq 2" 20
sleep 2; shot 1-nearby
key x; sleep 1                 # 第一格 lent → 详情，写着从附近的谁装
shot 2-detail
key x
check "从附近的掌机装了 lent" wait_for "\[market\] installed lent 1.0.0.*through the nearby device 10.0.2.2:$PEER_PORT" 60
sleep 1; key z; sleep 6        # B 回「附近」，等它再问一次：lent 装了，第一格是 fresh
shot 3-after
key x; sleep 1; key x
check "fresh 的包被换过：不装" wait_for "cannot install fresh.*the sha256 of the package does not match the list" 30
key z; sleep 6                 # B 回「附近」，等它再问一次

echo "== 拿的这头：人自己做的游戏（ADR 0087）"
# 格子：fresh（集市的），再是假掌机上自己做的 lent、mycat（照名字排）。
shot 5-own-tiles
key right right x; sleep 1     # mycat 的问话页
shot 6-own-ask
check "只看问话页：还没装" bash -c "! sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'installed mycat'"
key x
check "按了 A：从附近装了 mycat，日志写着没签名" wait_for "\[nearby\] installed mycat 0.1.0 from the nearby device 10.0.2.2:$PEER_PORT: not signed" 60
sleep 6; shot 7-own-installed  # 回了「附近」，mycat 那格写着装了
# 假掌机把 mycat 换成要联网的：再装一次，不装，旧的留着。
cp "$OWN/net/pkg/mycat-0.1.0.qpk" "$PEER/nearby/own/mycat"
key right right x; sleep 1; key x
check "要联网的不装" wait_for "cannot install mycat from 10.0.2.2:$PEER_PORT: mycat needs permissions" 30
sleep 1; shot 8-own-refused
key z; sleep 1
key right x; sleep 1           # lent：这台有集市装的同名 app
shot 9-own-taken
key x; sleep 1                 # 页上只有「回去」
check "同名的没装" bash -c "! sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'installed lent .* from the nearby device'"

echo "== 给的这头（还开着「附近」）"
T=$(mktemp -d)
check "apps 里有 lent" bash -c "[ \"\$(curl -s -m 5 http://127.0.0.1:$SHARE_PORT/nearby/apps)\" != '' ] && curl -s -m 5 http://127.0.0.1:$SHARE_PORT/nearby/apps | grep -q '\"lent\"'"
check "lent 的包能拿" test "$(share "$T/lent.qpk" pkg/lent)" = 200
check "包的 sha256 和列表一样" test "$(shasum -a 256 "$T/lent.qpk" | cut -d' ' -f1)" = "$LENT_SHA"
check "日志说给了 lent" wait_for "\[nearby\] sent lent to" 5
check "列表能拿" test "$(share "$T/list.json" list.json)" = 200
check "没装的 plain 拿不到" test "$(share "$T/x" pkg/plain)" = 404
check "别的文件拿不到" test "$(share "$T/x" from.json)" = 404
check "own 里有推送装的 made" bash -c "curl -s -m 5 http://127.0.0.1:$SHARE_PORT/nearby/own | grep -q '\"made\"'"
check "own 里没有集市装的 lent" bash -c "! curl -s -m 5 http://127.0.0.1:$SHARE_PORT/nearby/own | grep -q '\"lent\"'"
check "own 里有从附近装的 mycat" bash -c "curl -s -m 5 http://127.0.0.1:$SHARE_PORT/nearby/own | grep -q '\"mycat\"'"
check "made 的包能拿" test "$(share "$T/made.qpk" own/made)" = 200
check "包里有清单和 .wasm" bash -c "tar tzf '$T/made.qpk' | grep -q '^made/app.toml$' && tar tzf '$T/made.qpk' | grep -q '^made/bin/made.wasm$'"
check "包里没有记号和本机码" bash -c "! tar tzf '$T/made.qpk' | grep -q 'from-push\|\.native\|cwasm'"
check "日志说给了 made，写着没签名" wait_for "\[nearby\] sent made (homemade, not signed) to" 5
check "集市装的 lent 不能当自己做的拿" test "$(share "$T/x" own/lent)" = 404
check "从附近装的 mycat 接着往下给" test "$(share "$T/mycat.qpk" own/mycat)" = 200
check "mycat 的包里没有上一台的记号和本机码" bash -c "tar tzf '$T/mycat.qpk' | grep -q '^mycat/app.toml$' && ! tar tzf '$T/mycat.qpk' | grep -q 'from-nearby\|\.native\|cwasm'"
key z; sleep 2                 # B 回家
check "回家：端口关了，mDNS 撤了" wait_for "\[nearby\] off" 5
check "回家以后拿不到" bash -c "[ \"\$(curl -s -m 5 -o /dev/null -w '%{http_code}' http://127.0.0.1:$SHARE_PORT/nearby/apps)\" != 200 ]"
rm -rf "$T"
shot 4-home
# 屏没卡住（关「附近」时屏拿着自己的锁）：再开一次，端口又开了。
key z z z; key down up up x; sleep 3; key left left x
check "再开「附近」：屏还在动，端口又开了" bash -c "[ \$(sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -c '\[nearby\] nearby handhelds can install from port 7350') -ge 2 ]"
key z z; sleep 1

clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
for f in "$SHOTS"/*.ppm; do sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null 2>&1 && rm -f "$f"; done
if [ -z "$fail" ]; then echo "== 附近的掌机互相装在 QEMU 里走通了，截图在 $SHOTS"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
