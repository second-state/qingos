#!/usr/bin/env bash
# 参考机型 handheld 在 QEMU 里装 app 的三条路（ADR 0034）：
#   插着的卡：卡上 games 目录里的 .qpk 开机时装上，不问（机型也认「游戏」目录，qcore 的单元测试验）；
#   开发机推：POST /api/apps/push。开发者模式下同名的直接换、换完打开；新的屏上问一句，按 A 才装；
#   要权限的包推不进来；
#   控制台从网址装：POST /api/apps/stage 再 /api/apps/install。和推送一样，新的屏上问一句，按 A 才装（ADR 0080 第 9 条）。
#   换同名的新版多要了权限：屏上问，写着多要的；按 B 旧的留着，按 A 换上（ADR 0080 第 9 条）。推的包不许要权限，这项走网址。
#   不在开发者模式（第二次开机）：也能推，每次都在屏上问，同一个再推也问（ADR 0080 第 9 条）。
# 包里带的本机码不用，设备从 .wasm 编，放在 .native/（ADR 0034 第 9 条）：包里的 bin/、.native/ 下的 .cwasm 是 full-color 编的，跑的要是 block 的画面。
# 带符号链接的、没有 .wasm 的、command 是 bin/.cwasm 的包装不上。
# 要局域网（lan）的卡上不装、推不进来；卡上和集市装的 kept 同名的包不换它（ADR 0034 第 10 条）。
# 参考机型 handheld 的界面默认是英文：日志里问话的字是英文的。
# 包用 crates/full-block 编：和 vibeplay pack 出的一样，是 app.toml 加 bin/<名字>.wasm、bin/<名字>.cwasm 的 tar.gz。
#
#   MACHINE=handheld ARCH=arm64 image/docker/build.sh   # 先出参考机型 handheld 的镜像
#   image/push-test.sh                                               # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
export LC_ALL=en_US.UTF-8   # mtools 写中文的目录名
OUT=image/out/unoq
grep -q '^dir *= *\[.*"games"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是参考机型 handheld 的镜像：先 MACHINE=handheld ARCH=arm64 image/docker/build.sh"; exit 1; }
command -v mcopy >/dev/null || { echo "要 mtools：brew install mtools"; exit 1; }
LOG=$OUT/push.log
SHOTS=$OUT/push-shots
STATE=$OUT/push-state.img
CARD=$OUT/push-card.img
MON=$OUT/push-monitor.sock
FIFO=$OUT/push.fifo
PORT=18080
WORK=$(mktemp -d)

echo "== 编 block，打三个包：卡上的 block、新的 block-two、要联网的 block-net"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block -p full-color || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
pkg() {  # pkg <名字> <标题> [清单多加的一行]：打成 $WORK/<名字>.qpk
  local d=$WORK/$1
  mkdir -p "$d/bin" "$d/.native"
  sed -e "s/^name *=.*/name = \"$1\"/" -e "s/^title *=.*/title = \"$2\"/" -e "s#^command *=.*#command = \"bin/$1.cwasm\"#" crates/full-block/app.toml > "$d/app.toml"
  [ -n "${3:-}" ] && echo "$3" >> "$d/app.toml"
  cp target/wasm32-unknown-unknown/release/full_block.wasm "$d/bin/$1.wasm"
  # 包里的本机码是另一个 app（full-color）编的：设备要是用了它，屏上就不是 block 的画面。
  # 设备放本机码的地方（.native/）也放一份：设备也不能用。
  target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_color.wasm "$d/bin/$1.cwasm" aarch64-unknown-linux-musl >/dev/null || exit 1
  cp "$d/bin/$1.cwasm" "$d/.native/$1.cwasm"
  tar czf "$WORK/$1.qpk" -C "$d" app.toml bin .native
}
pkg block 方块
pkg block-two 方块二
pkg block-three 方块三
pkg block-net 联网方块 "network = true"
pkg block-url 网址方块 "network = true" && mv "$WORK/block-url.qpk" "$WORK/block-url-net.qpk"
pkg block-url 网址方块
pkg block-lan 局域网方块 "lan = true"
pkg kept 卡上的同名
pkg bare 没有wasm && rm "$WORK/bare/bin/bare.wasm" && tar czf "$WORK/bare.qpk" -C "$WORK/bare" app.toml bin
# command 是 bin/.cwasm（只有扩展名）：旁边放本机码和照 with_extension 算的 bin/.cwasm.wasm。不装。
pkg dot 点 && sed -i.bak 's#^command *=.*#command = "bin/.cwasm"#' "$WORK/dot/app.toml" && cp "$WORK/dot/bin/dot.cwasm" "$WORK/dot/bin/.cwasm" \
  && cp "$WORK/dot/bin/dot.wasm" "$WORK/dot/bin/.cwasm.wasm" && tar czf "$WORK/dot.qpk" -C "$WORK/dot" app.toml bin
# 带一个符号链接，指到设备上的配置：解包时拒绝。
pkg peek 偷看 && ln -s /etc/qing.toml "$WORK/peek/cover.png" && tar czf "$WORK/peek.qpk" -C "$WORK/peek" app.toml bin cover.png

echo "== 卡：FAT，games 目录里放 block.qpk，旁边一个不相干的文件"
rm -f "$CARD"; truncate -s 32M "$CARD"; mformat -i "$CARD" -F :: || exit 1
mmd -i "$CARD" ::games && mcopy -i "$CARD" "$WORK/block.qpk" "$WORK/bare.qpk" "$WORK/peek.qpk" "$WORK/dot.qpk" "$WORK/block-lan.qpk" "$WORK/kept.qpk" ::games/ && echo x > "$WORK/notes.txt" && mcopy -i "$CARD" "$WORK/notes.txt" ::games/ || exit 1
# 状态盘上先有一个 kept，当作集市装的：目录里没有 .from-card、.from-push。
SEED=$WORK/seed; mkdir -p "$SEED/apps/kept/bin" "$SEED/apps/kept/.native"; touch "$SEED/apps/.cwasm-scrubbed"
sed -e 's/^name *=.*/name = "kept"/' -e 's/^title *=.*/title = "集市装的"/' -e 's#^command *=.*#command = "bin/kept.cwasm"#' crates/full-block/app.toml > "$SEED/apps/kept/app.toml"
cp target/wasm32-unknown-unknown/release/full_block.wasm "$SEED/apps/kept/bin/kept.wasm"
target/release/qwasm-compile target/wasm32-unknown-unknown/release/full_block.wasm "$SEED/apps/kept/.native/kept.cwasm" aarch64-unknown-linux-musl >/dev/null || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$SEED" "$STATE"

rm -f "$FIFO" "$MON"; mkfifo "$FIFO"; mkdir -p "$SHOTS"
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
# 控制台从网址装：宿主机上起一个文件服务，虚拟机里是 10.0.2.2。
WEB=18090
python3 -I -m http.server "$WEB" --bind 127.0.0.1 --directory "$WORK" >/dev/null 2>&1 & H=$!
( QING_DEV=1 QING_CARD=$CARD QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_CONSOLE_PORT=$PORT ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $H 2>/dev/null; exec 3>&-; rm -rf "$FIFO" "$STATE" "$CARD" "$WORK"' EXIT
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
shot() { rm -f "$SHOTS/$1.ppm"; mon "screendump $PWD/$SHOTS/$1.ppm"; for _ in $(seq 20); do [ -s "$SHOTS/$1.ppm" ] && break; sleep 0.2; done; }

check "开机" wait_for "type a sentence" 150
check "卡挂上了（只读）" wait_for "card /dev/.* mounted on /run/card (read-only)" 1
check "卡上的 block.qpk 装上了" wait_for "block.qpk on the card: installed 方块" 1
! clean | grep -q "notes.txt"; check "卡上别的文件不管" test $? -eq 0
check "卡上带符号链接的不装" wait_for "peek.qpk on the card: the package has a symbolic link" 1
check "卡上没有 .wasm 的不装" wait_for "bare.qpk on the card: the package has no bin/bare.wasm" 1
check "卡上 command 是 bin/.cwasm 的不装" wait_for "dot.qpk on the card: the command of .* must be a .cwasm in the package" 1
check "卡上要局域网的不装" wait_for "block-lan.qpk on the card: it needs permissions" 1
check "卡上的包不换集市装的同名 app" wait_for "kept.qpk on the card: kept has the same name as an installed app" 1
check "卡上的 block 在后台从 .wasm 编了本机码" wait_for "block compiled from .wasm" 120
CODE=$(clean | grep -o "password [0-9]\{6\}" | head -1 | cut -d' ' -f2)
check "串口上有控制台口令（${CODE:-无}）" test -n "${CODE:-}"
api() { curl -s -m 90 -H "x-qing-code: $CODE" "$@"; }

r=$(api "http://127.0.0.1:$PORT/api/apps/push")
check "配对：口令对、开发者模式开着，回 200（${r}）" grep -q '"apps":\[.*"block"' <<<"$r"
r=$(curl -s -o /dev/null -w '%{http_code}' -H "x-qing-code: 0000x" "http://127.0.0.1:$PORT/api/apps/push")
check "口令不对回 401（${r}）" test "$r" = 401

shot 0-home
r=$(api -X POST --data-binary @"$WORK/block.qpk" "http://127.0.0.1:$PORT/api/apps/push")
check "再推同名的 block：不问，直接换（${r}）" grep -q '"state":"updated"' <<<"$r"
sleep 2
shot 1-opened
python3 -I - "$SHOTS/1-opened.ppm" <<'PY'
import sys
px = open(sys.argv[1], "rb").read().split(maxsplit=4)[4]
bg = sum(1 for i in range(0, len(px) - 2, 30) if abs(px[i] - 0x10) <= 2 and abs(px[i + 1] - 0x18) <= 2 and abs(px[i + 2] - 0x30) <= 2)
sys.exit(0 if bg > len(px) // 30 * 0.5 else 1)
PY
check "换完打开了：屏上是 block 的画面" test $? -eq 0

r=$(api -X POST --data-binary @"$WORK/block-net.qpk" -w ' %{http_code}' "http://127.0.0.1:$PORT/api/apps/push")
check "要联网的推不进来（${r}）" grep -q "不要权限的整屏 app.* 400$" <<<"$r"
r=$(api -X POST --data-binary @"$WORK/block-lan.qpk" -w ' %{http_code}' "http://127.0.0.1:$PORT/api/apps/push")
check "要局域网的推不进来（${r}）" grep -q "不要权限的整屏 app.* 400$" <<<"$r"
r=$(api -X POST --data-binary @"$WORK/bare.qpk" -w ' %{http_code}' "http://127.0.0.1:$PORT/api/apps/push")
check "没有 .wasm 的推不进来（${r}）" grep -q "包里没有 bin/bare.wasm.* 400$" <<<"$r"
r=$(api -X POST --data-binary @"$WORK/dot.qpk" -w ' %{http_code}' "http://127.0.0.1:$PORT/api/apps/push")
check "command 是 bin/.cwasm 的推不进来（${r}）" grep -q "command 要是包里的 .cwasm.* 400$" <<<"$r"
r=$(api -X POST --data-binary @"$WORK/peek.qpk" -w ' %{http_code}' "http://127.0.0.1:$PORT/api/apps/push")
check "带符号链接的推不进来（${r}）" grep -q "符号链接.* 400$" <<<"$r"

r=$(api -X POST -d "{\"url\":\"http://10.0.2.2:$WEB/block-url.qpk\"}" "http://127.0.0.1:$PORT/api/apps/stage")
check "从网址暂存 block-url（${r:0:80}）" grep -q '"ok":true' <<<"$r"
STAGE=$(python3 -I -c 'import json,sys; print(json.loads(sys.argv[1]).get("stage",""))' "$r")
# 新的：屏上问一句，请求等着。先按 B 不装，再暂存一次按 A 装。
api -X POST -d "{\"stage\":\"$STAGE\"}" "http://127.0.0.1:$PORT/api/apps/install" > "$WORK/url.json" & P=$!
check "从网址装新的：屏上问了，写着不要权限" wait_for "asking on the screen to install: 网址方块 (A new app from your computer. It needs no access.)" 10
sleep 1
shot 2-url-new
mon "sendkey z"
wait $P
check "按 B 不装（$(head -c 80 "$WORK/url.json")）" grep -q '"state":"declined"' "$WORK/url.json"
r=$(api -X POST -d "{\"url\":\"http://10.0.2.2:$WEB/block-url.qpk\"}" "http://127.0.0.1:$PORT/api/apps/stage")
STAGE=$(python3 -I -c 'import json,sys; print(json.loads(sys.argv[1]).get("stage",""))' "$r")
api -X POST -d "{\"stage\":\"$STAGE\"}" "http://127.0.0.1:$PORT/api/apps/install" > "$WORK/url.json" & P=$!
sleep 3
mon "sendkey x"
wait $P
r=$(cat "$WORK/url.json")
check "按 A 装上、起来了（${r:0:80}）" grep -q '"ok":true' <<<"$r"
check "从网址装的从 .wasm 编了本机码" wait_for "block-url compiled from .wasm" 1
net() { api "http://127.0.0.1:$PORT/api/apps" | python3 -I -c 'import json,sys; print([a.get("network") for a in json.load(sys.stdin) if a["name"] == "block-url"])'; }
# 新版多要联网：屏上问，只写多出来的。按 B 旧的留着；再装一次，按 A 换上。
r=$(api -X POST -d "{\"url\":\"http://10.0.2.2:$WEB/block-url-net.qpk\"}" "http://127.0.0.1:$PORT/api/apps/stage")
STAGE=$(python3 -I -c 'import json,sys; print(json.loads(sys.argv[1]).get("stage",""))' "$r")
api -X POST -d "{\"stage\":\"$STAGE\"}" "http://127.0.0.1:$PORT/api/apps/install" > "$WORK/more.json" & P=$!
check "多要联网的新版：屏上问了，写着多要的" wait_for "asking on the screen to install: 网址方块 (update. From your computer. It replaces the installed one. It needs: Internet. New: Internet.)" 10
sleep 1
shot 3-url-more
mon "sendkey z"
wait $P
check "按 B 不换（$(head -c 80 "$WORK/more.json")）" grep -q '"state":"declined"' "$WORK/more.json"
r=$(net); check "旧的还在，不联网（${r}）" test "$r" = "[False]"
r=$(api -X POST -d "{\"url\":\"http://10.0.2.2:$WEB/block-url-net.qpk\"}" "http://127.0.0.1:$PORT/api/apps/stage")
STAGE=$(python3 -I -c 'import json,sys; print(json.loads(sys.argv[1]).get("stage",""))' "$r")
api -X POST -d "{\"stage\":\"$STAGE\"}" "http://127.0.0.1:$PORT/api/apps/install" > "$WORK/more.json" & P=$!
sleep 3
mon "sendkey x"
wait $P
check "按 A 换上了（$(head -c 80 "$WORK/more.json")）" grep -q '"ok":true' "$WORK/more.json"
r=$(net); check "新版联网（${r}）" test "$r" = "[True]"
r=$(api -X POST -d "{\"url\":\"http://10.0.2.2:$WEB/peek.qpk\"}" "http://127.0.0.1:$PORT/api/apps/stage")
check "从网址装带符号链接的不收（${r:0:80}）" grep -q 'symbolic link.*"ok":false' <<<"$r"

# 新的：屏上问一句。请求等着，按 A（QEMU 里是 X 键）才回。
api -X POST --data-binary @"$WORK/block-two.qpk" "http://127.0.0.1:$PORT/api/apps/push" > "$WORK/two.json" & P=$!
sleep 3
shot 2-ask
python3 -I - "$SHOTS/1-opened.ppm" "$SHOTS/2-ask.ppm" <<'PY'
import sys
a, b = (open(f, "rb").read().split(maxsplit=4)[4] for f in sys.argv[1:3])
n = sum(1 for i in range(0, min(len(a), len(b)), 30) if abs(a[i] - b[i]) > 12)
sys.exit(0 if n > len(a) // 30 // 10 else 1)
PY
check "推新的 block-two：屏上换成问话，游戏停下" test $? -eq 0
kill -0 $P 2>/dev/null; check "人按之前，请求等着" test $? -eq 0
mon "sendkey x"
wait $P
check "按 A 装上了（$(cat "$WORK/two.json")）" grep -q '"state":"installed"' "$WORK/two.json"
r=$(api "http://127.0.0.1:$PORT/api/apps/push")
check "两个都在跑（${r}）" grep -q '"block-two"' <<<"$r"

clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }

echo "== 关机，不开开发者模式再开机"
exec 3>&-
for _ in $(seq 60); do kill -0 $Q 2>/dev/null || break; sleep 1; done
kill $Q 2>/dev/null; wait $Q 2>/dev/null
LOG=$OUT/push-nodev.log
rm -f "$MON"
( QING_TOUCH=0 QING_STATE=$STATE QING_SCREEN=720x480 QING_MONITOR=$MON QING_CONSOLE_PORT=$PORT ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
check "开机（不是开发者模式）" wait_for "type a sentence" 150
CODE=$(clean | grep -o "password [0-9]\{6\}" | head -1 | cut -d' ' -f2)
check "串口上有控制台口令（${CODE:-无}）" test -n "${CODE:-}"
r=$(api -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/api/screen")
check "看屏还要开发者模式（${r}）" test "$r" = 403
r=$(api "http://127.0.0.1:$PORT/api/apps/push")
check "配对不要开发者模式（${r:0:60}）" grep -q '"device"' <<<"$r"
# 新的：按 B 不装。
api -X POST --data-binary @"$WORK/block-three.qpk" "http://127.0.0.1:$PORT/api/apps/push" > "$WORK/three.json" & P=$!
check "推新的 block-three：屏上问了" wait_for "asking on the screen to install: 方块三 (A new app from your computer. It needs no access.)" 60
sleep 1
shot 4-nodev-new
mon "sendkey z"
wait $P
check "按 B 没装（$(cat "$WORK/three.json")）" grep -q '"state":"declined"' "$WORK/three.json"
installed() { api "http://127.0.0.1:$PORT/api/apps" | grep -c '"name":"block-three"'; }
r=$(installed); check "block-three 不在（${r}）" test "$r" = 0
# 再推按 A：装上。
api -X POST --data-binary @"$WORK/block-three.qpk" "http://127.0.0.1:$PORT/api/apps/push" > "$WORK/three.json" & P=$!
sleep 4
mon "sendkey x"
wait $P
check "按 A 装上了（$(cat "$WORK/three.json")）" grep -q '"state":"installed"' "$WORK/three.json"
# 同一个再推：还问。
api -X POST --data-binary @"$WORK/block-three.qpk" "http://127.0.0.1:$PORT/api/apps/push" > "$WORK/three.json" & P=$!
check "同一个再推：屏上还问" wait_for "asking on the screen to install: 方块三 (update. From your computer. It replaces the installed one. It needs no access.)" 30
sleep 1
shot 5-nodev-again
mon "sendkey x"
wait $P
check "按 A 换上了（$(cat "$WORK/three.json")）" grep -q '"state":"updated"' "$WORK/three.json"
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== 卡上装、开发机推、从网址装、不在开发者模式推都走通了（截图在 ${SHOTS}）"; else echo "== 有一项没过，看 $LOG 和 $SHOTS"; exit 1; fi
