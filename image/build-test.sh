#!/usr/bin/env bash
# 云上编译（ADR 0063）在 QEMU 里的验收。宿主机上起假外网（image/fakeweb.py）：假的 Claude、假的登录、假的编译服务。
# 状态盘的工作区里先放两个 app 的源码：rocks（编得过）、broken（有 compile_error!）。键盘当按键，走一遍：
#   一、开发者模式：编 rocks。没登录，屏上出码；后台问到令牌，存下来。
#   二、再编 rocks：源码发出去（只有那五样，build.rs 和别的文件不发），拿回包，设备从 .wasm 编本机码，屏上问装不装，按 A，装上打开。
#   三、编 broken：编译器的输出交回模型。
#   四、不开开发者模式：没有 qing.build。
#
#   MACHINE=handheld PRODUCT=build ARCH=arm64 image/docker/build.sh   # 先出带工作区和 [build] 的镜像
#   image/build-test.sh                                                # Mac 上约四分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[build\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "镜像没有 [build]：先 MACHINE=handheld PRODUCT=build ARCH=arm64 image/docker/build.sh"; exit 2; }
PORT=8768
N=0
LOG=$OUT/build-0.log
FIFO=$OUT/build.fifo
STATE=$OUT/build-state.img
MON=$OUT/build-monitor.sock
WORK=$(mktemp -d)
WEB=; Q=
trap 'kill $WEB $Q 2>/dev/null; rm -rf "$FIFO" "$STATE" "$WORK"' EXIT

echo "== 编假编译服务回的包（block 的 wasm，只带 .wasm，和集市的包一样）"
cargo build --release --quiet --target wasm32-unknown-unknown -p full-block || exit 1
python3 -I - "$WORK/rocks.qpk" target/wasm32-unknown-unknown/release/full_block.wasm <<'PY'
import io, sys, tarfile
out, wasm = sys.argv[1], open(sys.argv[2], "rb").read()
manifest = b'[app]\nname = "rocks"\ntitle = "rocks"\nversion = "0.1.0"\ncommand = "bin/rocks.cwasm"\nscreen = "full"\nrate_hz = 60\nmemory_mb = 16\n'
with tarfile.open(out, "w:gz") as t:
    for name, data in (("app.toml", manifest), ("bin/rocks.wasm", wasm)):
        i = tarfile.TarInfo(name); i.size = len(data); t.addfile(i, io.BytesIO(data))
PY

# 工作区在状态盘的 /workspace（设备上是 /var/qing/workspace）。
SRC=$WORK/state
for app in rocks broken; do
  d=$SRC/workspace/$app; mkdir -p "$d/src" "$d/assets"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\n' "$app" > "$d/Cargo.toml"
  printf '[app]\nname = "%s"\n' "$app" > "$d/app.toml"
  echo 'fn main() {}' > "$d/src/main.rs"
  echo 'fn main() { println!("不该发出去"); }' > "$d/build.rs"
  echo '不该发出去' > "$d/notes.txt"
  echo 'pixels' > "$d/assets/ship.txt"
done
echo 'compile_error!("故意的");' > "$SRC/workspace/broken/src/main.rs"

fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
has() { clean | grep -q -- "$1"; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
boot() {  # 开一次机，等到能说话。$1 是给 run.sh 的环境变量
  N=$((N + 1)); LOG=$OUT/build-$N.log
  rm -f "$FIFO" "$MON"; mkfifo "$FIFO"
  ( env $1 QING_TOUCH=0 QING_SCREEN=720x480 QING_MONITOR=$MON QING_STATE=$STATE QING_CONSOLE_PORT=8082 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  wait_for "type a sentence" 150
}
halt() { printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-; }
CON=http://127.0.0.1:8082
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
claude() {
  CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
  api -X POST -d "{\"backend\":\"anthropic\",\"model\":\"claude-haiku-4-5-20251001\",\"base_url\":\"http://10.0.2.2:$PORT/anthropic\",\"key\":\"sk-build-test\"}" "$CON/api/model" >/dev/null
}
say() { api -X POST --data-binary "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")" "$CON/api/say" >/dev/null; }
# 守门人的问话：等它出来，过两秒按控制台的 B（以后都行，第二次不再问）。控制台的 A、B、C 算实体键；机身的 B 是取消。
allow_always() { wait_for "允许吗" 30 && sleep 2 && api -X POST -d '{"which":"B"}' "$CON/api/key" | grep -q '"ok":true'; }
# 屏上问装不装（不进日志）：没装上就隔三秒按一下 A，最多 $2 秒。
press_a_until() { for _ in $(seq $(($2 / 3))); do has "$1" && return 0; mon "sendkey x"; sleep 3; done; has "$1"; }

BUILD_DIR=$WORK BUILD_PKG=$WORK/rocks.qpk python3 image/fakeweb.py $PORT >/dev/null 2>&1 & WEB=$!
rm -f "$STATE"; truncate -s 300M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$SRC" "$STATE"

echo "== 一、没登录：屏上出码，后台拿到令牌"
check "开机（开发者模式）" boot QING_DEV=1
claude
say '编一下：rocks'
# 远端档第一次问人。
check "源码要出设备，先问人" allow_always
check "要先登录，码交回模型" wait_for "user_code QING-1234" 30
check "后台问到令牌，存下来" wait_for "\[build\] tester signed in" 20

echo "== 二、编 rocks：发源码，拿回包，装上打开"
say '编一下：rocks'
check "设备编了本机码，屏上问过，装上了" press_a_until "\[build\] rocks ([0-9]* bytes of source) built: rocks installed" 60
check "只发了那五样" grep -qx "Cargo.toml app.toml assets assets/ship.txt src src/main.rs" "$WORK/names.txt"
check "装进去、打开了" has "cloud build rocks.*new install"

echo "== 三、编 broken：编译器的输出交回模型"
say '编一下：broken'
check "编译器的输出交回模型" wait_for "log 编译服务回 422：error: 故意的编译错误" 30
halt
check "令牌存在状态盘上，只有 root 能读" test "$(debugfs -R 'stat /build.token' "$STATE" 2>/dev/null | grep -o 'Mode: *0600')" != ""

echo "== 四、不开开发者模式：没有 qing.build"
check "开机（不开开发者模式）" boot ""
claude
say '编一下：rocks'
# 串口上 QEMU 和运行时的输出会互相插行，不按日志查登记了没有：假的 Claude 拿不到这个工具，就说不会。
check "没有 qing.build，模型拿不到这个工具" wait_for "（假的 Claude）这个我不会" 30
halt

if [ -z "$fail" ]; then echo "== 云上编译在 QEMU 里验过了"; else echo "== 有一步没过，看 $OUT/build-*.log"; exit 1; fi
