#!/usr/bin/env bash
# 项目列表、会话页和玩着改（ADR 0077）在 QEMU 里的验收。镜像和 image/build-test.sh 用同一份（PRODUCT=build）。
# 宿主机上起假外网（image/fakeweb.py）：假的 Claude、假的编译服务。状态盘上先放好登录令牌，工作区是空的。键盘当按键，走一遍：
#   一、家上进项目列表，按「新建一个」：从 agent 包的模板建出 app1，进它的会话页。
#   二、说「改坏」：改之前留了上一版，编不过，会话页里是没编过的卡。
#   三、按 Y 退回上一版：源码换回去，再编，会话页里问装不装，按 A，装上打开。
#   四、玩着改：在玩编出来的 app 时说「改一下」，盖上会话条，编好换新版，收起。
#   五、在玩时按住说话键（键盘的 R）：盖上会话条，底栏是录音条；B 接着玩。
# 每一步截一张屏，放在 image/out/project-shots/。
#
#   MACHINE=handheld PRODUCT=build ARCH=arm64 image/docker/build.sh   # 先出带工作区、[build]、[projects] 的镜像
#   image/project-test.sh                                              # Mac 上约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[projects\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "镜像没有 [projects]：先 MACHINE=handheld PRODUCT=build ARCH=arm64 image/docker/build.sh"; exit 2; }
PORT=8768
LOG=$OUT/project.log
FIFO=$OUT/project.fifo
STATE=$OUT/project-state.img
MON=$OUT/project-monitor.sock
SHOTS=image/out/project-shots
rm -rf "$SHOTS"; mkdir -p "$SHOTS"
WORK=$(mktemp -d)
WEB=; Q=
trap 'kill $WEB $Q 2>/dev/null; rm -rf "$FIFO" "$STATE" "$WORK"' EXIT

echo "== 编假编译服务回的包（block 的 wasm，只带 .wasm）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
python3 -I - "$WORK/rocks.qpk" target/wasm32-unknown-unknown/release/full_block.wasm <<'PY'
import io, sys, tarfile
out, wasm = sys.argv[1], open(sys.argv[2], "rb").read()
manifest = b'[app]\nname = "rocks"\ntitle = "rocks"\nversion = "0.1.0"\ncommand = "bin/rocks.cwasm"\nscreen = "full"\nrate_hz = 60\nmemory_mb = 16\n'
with tarfile.open(out, "w:gz") as t:
    for name, data in (("app.toml", manifest), ("bin/rocks.wasm", wasm)):
        i = tarfile.TarInfo(name); i.size = len(data); t.addfile(i, io.BytesIO(data))
PY
SRC=$WORK/state
mkdir -p "$SRC/workspace"
printf 'vp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' > "$SRC/build.token"
chmod 600 "$SRC/build.token"

fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
has() { clean | grep -q -- "$1"; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { mon "sendkey $1"; sleep "${2:-1}"; }
CON=http://127.0.0.1:8082
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
say() { api -X POST --data-binary "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")" "$CON/api/say" >/dev/null; }
# 屏上问装不装（不进日志）：没装上就隔三秒按一下 A，最多 $2 秒。
press_a_until() { for _ in $(seq $(($2 / 3))); do has "$1" && return 0; key x 3; done; has "$1"; }
# 守门人第一次问远端档（源码出设备）：按控制台的 B（以后都行）。没问就算了。
allow_always() { wait_for "允许吗" 20 && sleep 2 && shot ask && api -X POST -d '{"which":"B"}' "$CON/api/key" >/dev/null; true; }
shot() { api -o "$SHOTS/$1.png" "$CON/api/screen"; }

BUILD_DIR=$WORK BUILD_PKG=$WORK/rocks.qpk python3 image/fakeweb.py $PORT >/dev/null 2>&1 & WEB=$!
rm -f "$STATE"; truncate -s 300M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$SRC" "$STATE"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"
# 拿一个文件当麦克风：屏上才有说话键（掌机的麦克风是插上的）。
( env QING_DEV=1 QING_TOUCH=0 QING_MIC=/usr/share/qing/test/mic.wav QING_SCREEN=720x480 QING_MONITOR=$MON QING_STATE=$STATE QING_CONSOLE_PORT=8082 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
check "开机（开发者模式）" wait_for "type a sentence" 150
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
api -X POST -d "{\"backend\":\"anthropic\",\"model\":\"claude-haiku-4-5-20251001\",\"base_url\":\"http://10.0.2.2:$PORT/anthropic\",\"key\":\"sk-project-test\"}" "$CON/api/model" >/dev/null

echo "== 一、进项目列表，新建"
# 家上只有「做东西」一行（掌机没有预装的游戏）：十字键出选中框，A 进去。列表是空的，选中框在「新建一个」上。
key down; key x 2; shot list; key x 3
check "从模板建了 app1" wait_for "\[project\] created app1 from the template" 20
check "进了 app1 的会话页，它是当前项目" wait_for "\[project\] current project: app1" 10
shot new

echo "== 二、说「改坏」：留上一版，编不过"
say '改坏'
allow_always
check "编不过，编译器的输出交回模型" wait_for "log 编译服务回 422" 40
sleep 3; shot failed

echo "== 三、退回上一版：再编，装上打开"
# 屏一直在 app1 的会话页上（不再换到「最近」）：Y（键盘的 A）是退回上一版。
key a 2
check "退回了上一版" wait_for "\[project\] app1 is back on the previous version" 20
wait_for "asking on the screen to install" 40 && sleep 1 && shot install
check "再编、屏上问过、装上了" press_a_until "\[build\] app1 ([0-9]* bytes of source) built: rocks installed" 60
# 改坏的那份编不过（假编译服务见 compile_error! 回 422）：这次编过了，说明源码换回了改之前留的那份。

echo "== 四、玩着改：说「改一下」"
sleep 3
say '改一下'
check "盖上玩着改的那一层" wait_for "\[project\] opened the edit layer: app1" 20
shot strip
# 串口上两行会插在一起：这句在守门人的日志和屏上的流里各有一份，认哪份都行。
check "编好换了新版" wait_for "编了 app1：updated" 60
check "收起那一层" wait_for "\[project\] closed the edit layer: app1" 10

echo "== 五、在玩时按住说话键"
sleep 3
mon "sendkey r 4000"; sleep 2; shot talk
check "按住说话：盖上会话条" wait_for "\[project\] hold to talk: showing the chat bar" 5
sleep 4; shot talk-done
key z 2
printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
# QEMU 开着时盘上的东西还在日志里没落盘：关了机再读。
check "模板里的名字换成了 app1" sh -c "debugfs -R 'cat /workspace/app1/app.toml' '$STATE' 2>/dev/null | grep -q 'name = \"app1\"'"
check "改过的源码在工作区里" sh -c "debugfs -R 'cat /workspace/app1/src/main.rs' '$STATE' 2>/dev/null | grep -q '改过'"
check "记下了 rocks 是 app1 编出来的" sh -c "debugfs -R 'cat /projects.json' '$STATE' 2>/dev/null | grep -q '\"app1\": \"rocks\"'"

if [ -z "$fail" ]; then echo "== 项目列表、会话页和玩着改在 QEMU 里验过了（截屏在 ${SHOTS}）"; else echo "== 有一步没过，看 $LOG"; exit 1; fi
