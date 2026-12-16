#!/usr/bin/env bash
# 真模型下说话做游戏（ADR 0063 第 9 条）：回合预算、压缩够不够，模型改不改对项目、编不编。不是验收，看的是毛病。
# 模型走 OpenAI 兼容的接口，默认 Sonnet 5.5（MODEL= 换）。地址和 key 不进仓库：BASE_URL、KEY_FILE 给。key 从文件读，不进日志、不进命令行。
# 编译服务是宿主机上的 image/fakeweb.py，BUILD_REAL=1：解开源码，跑 vibeplay pack 真编，编不过把编译器的输出交回去。
# 走一遍：项目页上新建 app1，然后说几句话（SAYS 里一行一句）。每句等到这一轮完（屏上「息」），最多 TURN_MAX 秒。
#
#   MACHINE=handheld PRODUCT=<产品目录> ARCH=arm64 image/docker/build.sh   # 产品目录：[workspace]、[build]、[projects]，agent 包用 VibePlay 的
#   BASE_URL=<模型的地址> KEY_FILE=<key 文件> image/make-real.sh        # 要网、要 vibeplay 命令；一句半分钟左右
#
# 出来的东西在 image/out/unoq/make-real/：串口日志 serial.log、每次编译的输出 builds.log、每句的统计 turns.txt、今天用的 token usage.json、每次问模型的输入和缓存命中 calls.txt。
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[projects\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "镜像没有 [projects]"; exit 2; }
KEY_FILE=${KEY_FILE:-}
[ -r "$KEY_FILE" ] || { echo "读不了 key：$KEY_FILE"; exit 2; }
command -v vibeplay >/dev/null || { echo "要 vibeplay 命令（vibeplay-sdk 的 cli）"; exit 2; }
MODEL=${MODEL:-anthropic/claude-sonnet-5-5}
[ -n "${BASE_URL:-}" ] || { echo "要 BASE_URL：模型的地址（OpenAI 兼容），照产品配置的 [model] base_url"; exit 2; }
TURN_MAX=${TURN_MAX:-600}
SAYS=${SAYS:-"做一个打砖块：十字键左右移挡板，A 发球，砖块打完就赢
球太慢了，快一倍
加一个分数，打掉一块砖加十分，分数画在左上角"}
PORT=8768
R=$OUT/make-real; rm -rf "$R"; mkdir -p "$R"
LOG=$R/serial.log
FIFO=$OUT/make-real.fifo
STATE=$OUT/make-real-state.img
MON=$OUT/make-real-monitor.sock
WORK=$(mktemp -d)
WEB=; Q=
trap 'kill $WEB $Q 2>/dev/null; rm -rf "$FIFO" "$STATE" "$WORK"' EXIT

SRC=$WORK/state
mkdir -p "$SRC/workspace"
printf 'vp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' > "$SRC/build.token"
chmod 600 "$SRC/build.token"

clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
lines() { clean | wc -l | tr -d ' '; }
since() { clean | tail -n +"$(($1 + 1))"; }
mon() { python3 image/monitor.py "$MON" "$1" >/dev/null; }
key() { mon "sendkey $1"; sleep "${2:-1}"; }
CON=http://127.0.0.1:8082
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
say() { api -X POST --data-binary "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")" "$CON/api/say" >/dev/null; }
builds() { grep -c '^== ' "$WORK/builds.log" 2>/dev/null || echo 0; }

BUILD_DIR=$WORK BUILD_REAL=1 python3 image/fakeweb.py $PORT >/dev/null 2>&1 & WEB=$!
rm -f "$STATE"; truncate -s 300M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$SRC" "$STATE"
rm -f "$FIFO" "$MON"; mkfifo "$FIFO"
( env QING_DEV=1 QING_TOUCH=0 QING_SCREEN=720x480 QING_MONITOR=$MON QING_STATE=$STATE QING_CONSOLE_PORT=8082 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
wait_for "type a sentence" 150 || { echo "没开起来，看 $LOG"; exit 1; }
CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
# key 从文件经标准输入给 curl，不进命令行、不进日志。
python3 -I - "$KEY_FILE" "$MODEL" "$BASE_URL" <<'PY' | api -X POST --data-binary @- "$CON/api/model" | grep -q '"ok":true' || { echo "设不了模型"; exit 1; }
import json, sys
key = open(sys.argv[1]).read().strip()
print(json.dumps({"backend": "openai", "model": sys.argv[2], "base_url": sys.argv[3], "key": key}))
PY
echo "== 模型 $MODEL"

echo "== 项目页上新建"
key down; key x 2; key x 3
wait_for "\[project\] created app1 from the template" 20 || { echo "没建出 app1"; exit 1; }

while IFS= read -r line <&4; do
  [ -n "$line" ] || continue
  echo "== 说：$line"
  from=$(lines); b0=$(builds); t0=$(date +%s); asked=0; done_=
  say "$line"
  while [ $(($(date +%s) - t0)) -lt "$TURN_MAX" ]; do
    sleep 2
    # 守门人问远端档：按控制台的 B（以后都行）。
    if [ $asked = 0 ] && since "$from" | grep -q "允许吗"; then
      sleep 1; api -X POST -d '{"which":"B"}' "$CON/api/key" >/dev/null; asked=1
    fi
    # 宿主机编好一个包以后，第一次装屏上会问：按 A 直到装上。
    if [ "$(builds)" != "$b0" ] && grep '^== ' "$WORK/builds.log" | tail -1 | grep -q 'exit 0' && ! since "$from" | grep -q "built: "; then key x 2; fi
    since "$from" | grep -q "○○○○○○○○  息" && { done_=1; break; }
  done
  secs=$(($(date +%s) - t0)); note=; [ -n "$done_" ] || note="（没等到这一轮完）"
  tools=$(since "$from" | grep -c '^\[guard\]')
  made=$(($(builds) - b0))
  ok=$(since "$from" | grep -c ' built: ')
  reply=$(since "$from" | grep '◆' | grep -v '允许吗' | tail -1 | sed 's/^ *◆ *//' | cut -c1-200)
  printf '%s\n  用时 %s 秒%s；工具 %s 次；编 %s 次，装上 %s 次\n  最后一句：%s\n' "$line" "$secs" "$note" "$tools" "$made" "$ok" "$reply" | tee -a "$R/turns.txt"
  sleep 5
done 4<<<"$SAYS"

api "$CON/api/model/usage" > "$R/usage.json"
printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-
cp "$WORK/builds.log" "$R/builds.log" 2>/dev/null
# 每次问模型的记录（输入、缓存命中、输出）：存储在状态盘上，关了机才读得全。
debugfs -R "dump /qing.db $R/qing.db" "$STATE" >/dev/null 2>&1
sqlite3 "$R/qing.db" "SELECT ts, input, cached, output FROM model_calls ORDER BY ts" > "$R/calls.txt" 2>/dev/null
mkdir -p "$R/app1"
for f in Cargo.toml app.toml src/lib.rs; do debugfs -R "cat /workspace/app1/$f" "$STATE" > "$R/app1/$(basename "$f")" 2>/dev/null; done
echo "== 完了，看 $R"
