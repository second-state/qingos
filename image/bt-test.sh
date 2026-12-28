#!/usr/bin/env bash
# 从网站装（ADR 0040、0081），在 QEMU 里验设备这头。QEMU 没有蓝牙：
#   内核用游戏机板子 rg34xxsp 的那个（编进了 vhci），测试盘上的 bt-fake 经 /dev/vhci 假一块低功耗蓝牙的芯片，
#   运行时开广播以后它当一个网页连上来，照 docs/BLUETOOTH.md 说话。六位数由这个脚本从日志里读出来，经 HTTP 给它。
# 验的：
#   设置里开蓝牙；集市的「网站」一栏开着才广播，回家就撤、控制器关掉。
#   六位数错满三次断开、屏上换一个；错的不收；对了能传。
#   网页带来的列表签名对、比掌机上的新才收；装 web1（从 .wasm 编）；sha256 对不上列表的 bad 不装；
#   要权限的 asks 在屏上列出来，按 A 才装。蓝牙进程是普通用户（uid 1060）。
# 截图放在 image/out/unoq/bt-shots/。
#
#   BOARD=rg34xxsp MACHINE=../vibeplay/machine PRODUCT=../vibeplay/product ARCH=arm64 image/docker/build.sh   # 板子的内核（或者只跑 image/board/rg34xxsp/build.sh）
#   QING_MARKET_URL=http://10.0.2.2:8791 MACHINE=handheld ARCH=arm64 image/docker/build.sh
#   image/bt-test.sh                         # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
PORT=8791
OUT=image/out/unoq
KERNEL=${QING_KERNEL:-image/out/rg34xxsp/Image}
KEY=image/out/market-test.pem
grep -q "^url *= *\"http://10.0.2.2:$PORT\"" "$OUT/rootfs/etc/qing.toml" 2>/dev/null \
  || { echo "镜像里没有假集市的地址：先 QING_MARKET_URL=http://10.0.2.2:$PORT MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
[ -x "$OUT/rootfs/bin/qbt" ] || { echo "镜像里没有蓝牙进程：机型要写 [bluetooth]"; exit 1; }
[ -x image/out/test/bt-fake ] || { echo "测试盘里没有 bt-fake：出镜像时机型要写 [bluetooth]"; exit 1; }
[ -f "$KERNEL" ] || { echo "没有 $KERNEL：先编 rg34xxsp 的内核"; exit 1; }
[ -f "$KEY" ] || { echo "没有 ${KEY}：出镜像时会生成"; exit 1; }
LOG=$OUT/bt.log
SHOTS=$OUT/bt-shots
STATE=$OUT/bt-state.img
MON=$OUT/bt-monitor.sock
FIFO=$OUT/bt.fifo
WEB=$(mktemp -d)

echo "== 编测试用的整屏 app（block 的 wasm），出假集市和网页要传的"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
WASM=target/wasm32-unknown-unknown/release/full_block.wasm
# 掌机自己拉的集市：seq 1。网页带来的：seq 2，bad 的 sha256 在列表里是错的，asks 要听一个端口（要人按 A）。
python3 -I image/market-list.py "$KEY" "$WASM" "$WEB" 1 plain:1.0.0 || exit 1
python3 -I image/market-list.py "$KEY" "$WASM" "$WEB/site" 2 web1:1.0.0 bad:1.0.0 'asks:1.0.0:listen = 9100' --bad-sha bad || exit 1

STATE_DIR=$(mktemp -d)
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
python3 -m http.server -d "$WEB" --bind 127.0.0.1 "$PORT" >/dev/null 2>&1 & H=$!
( QING_CONSOLE_PORT=${QING_CONSOLE_PORT:-18091} QING_KERNEL=$KERNEL QING_APPEND="qing.exec=/usr/share/qing/test/bt-fake,10.0.2.2:$PORT" \
  QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_DEV=1 ARCH=arm64 \
  image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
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
# KEY_GAP：两个键隔几秒。没有硬件虚拟化的机器上 QEMU 慢，0.5 秒会丢键，设成 1.5。
key() { for k in "$@"; do mon "sendkey $k"; sleep "${KEY_GAP:-0.5}"; done; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }
# 日志里最后一个六位数，放到网页拿的地方。
give_code() { clean | grep -o '\[bt\] code [0-9]\{6\}' | tail -1 | awk '{print $3}' > "$WEB/site/code"; [ -s "$WEB/site/code" ]; }

check "开机" wait_for "type a sentence" 150
check "假的控制器起来了" wait_for "\[bt-fake\] 控制器起来了" 30

echo "== 没开蓝牙：「网站」一栏不广播"
# 家上十字键第一下选中第一格，往上绕到「设置」，再往上是「集市」。进了集市选中框在第一格，往左是「网站」。
key down up up x; sleep 3
key left x; sleep 2
shot 1-off
check "蓝牙关着：没开广播" bash -c "! sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -q 'the Web tab is open'"

echo "== 设置 → 系统里开蓝牙"
key z z z; key down up x; sleep 2          # 设置：进来时没有选中框
key down x; sleep 2                        # 第一下选中「系统」
shot 2-system
# 系统页 720×480 上一页两行，蓝牙在第四页第二行（第一行是控制台）。第一页能按的：两个语言、重启、关机，第五个是「往下翻」。
# 翻页以后没有选中框。第二页有「app 自动更新」的开关：往下三格到「往下翻」。第三页没有能按的行：往下两格。
key down down down down down x; sleep 1
key down down down x; sleep 1
key down down x; sleep 1
key down down x; sleep 1
shot 3-system-on

echo "== 集市的「网站」一栏"
key z z z; key down up up x; sleep 3
key left x
check "开了广播" wait_for "\[bt\] the Web tab is open: advertising" 30
check "内核开了广播" wait_for "\[bt-fake\] 内核开了广播" 20
check "控制器只有低功耗、用会变的地址" wait_for "\[bt\] controller hci0" 5
check "蓝牙进程用普通用户听上了 ATT" wait_for "\[bt\] the bluetooth process is listening" 10
check "屏上有六位数" give_code
shot 4-site

echo "== 网页那头"
check "假网页连上了，找到了服务" wait_for "\[bt-fake\] ok 连上了，找到了服务" 60
check "六位数错满三次：连接断了" wait_for "\[bt-fake\] ok 六位数错满三次：连接断了" 90
check "运行时断开了错满的连接" wait_for "\[bt\] disconnected one connection" 5
check "屏上换了六位数" wait_for "\[bt\] wrong code three times: changed the code" 5
sleep 1; check "新的六位数" give_code
check "又连上了" wait_for "\[bt-fake\] ok 又连上了" 90
check "错的六位数不收" wait_for "\[bt-fake\] ok 错的六位数不收" 30
check "六位数对了" wait_for "\[bt-fake\] ok 六位数对了" 30
check "收下了网页带来的列表" wait_for "\[bt\] took the market list from the web page, seq 2" 60
check "装了 web1（从 .wasm 编）" wait_for "\[market\] installed web1 1.0.0.*through bluetooth (website)" 120
check "网页收到了每一步和「装好了」" wait_for "\[bt-fake\] ok 带着列表传了 web1，装好了" 10
shot 5-web1
check "sha256 对不上列表的 bad 不装" wait_for "\[bt-fake\] ok sha256 对不上列表的不装" 60
check "asks 要权限：等人按" wait_for "\[bt-fake\] 等人在掌机上按「安装」" 60
sleep 2; shot 6-ask
key x
check "按了 A，asks 装上" wait_for "\[market\] installed asks 1.0.0.*through bluetooth (website)" 120
check "网页看到要权限的也装好了" wait_for "\[bt-fake\] ok 要权限的 asks：人按了「安装」才装" 10
check "假网页做完了" wait_for "\[bt-fake\] 全部做完" 10
sleep 1; shot 7-done

echo "== 回家：关蓝牙"
key z; sleep 2
check "回家：广播撤了，控制器关了" wait_for "\[bt\] the Web tab is closed" 20
# 假网页最后还连着：关电时内核先断开它，原因 0x15 是「对方关电了」。
check "关电：连着的网页断开了" wait_for "\[bt-fake\] 内核断开了连接，原因 0x15" 10

clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
clean | grep -a "\[bt-fake\] FAIL\|\[bt-fake\] 不认的命令" | head -5
printf '/quit\n' >&3; sleep 2
for f in "$SHOTS"/*.ppm; do sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null 2>&1 && rm -f "$f"; done
if [ -z "$fail" ]; then echo "== 从网站装在 QEMU 里走通了，截图在 $SHOTS"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
