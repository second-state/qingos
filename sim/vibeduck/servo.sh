#!/usr/bin/env bash
# 舵机工具：仿真第 9.5 秒拔掉 12 号，第 12.5 秒插上一个出厂的 1 号。走完再拔：少了舵机，鸭子不接新的动作命令。查总线、改号、改增益、设保护，看 app 和 MCU 两头。
# 鸭子那时用着力，不自己认；人说了「放松」以后一直在弄舵机，自己认也不插进来（自己认在 adopt.sh）。
# 改号那一下舵机记录马上存；再起一次运行时，问「舵机记录」，看重启以后还在、12 号的旧记录收起来了。
# 假模型，说的话只走意图。仿真的舵机只有寄存器，改了不影响身体。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/servo.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/servo; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 40 --swap 12 --swap-at 9.5) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/servo.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
cp "$TMPDIR/qing-data/duck/servos.json" "$OUT/servos.json" 2>/dev/null
printf 'sleep 1500\n舵机记录\nsleep 500\n' > "$TMPDIR/again.txt"
timeout 20 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script "$TMPDIR/again.txt" --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/again.log"
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
log, mcu = open(f"{out}/qing.log").read(), open(f"{out}/mcu.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
check("舵机在用力：先说「放松」" in log and mcu.count("查总线：") == 2, "用着力时查总线、设保护：不做，叫人先放松")
check("13 号舵机的增益改成 KP 40、KD 10（这次开机有效）" in log, "走着时改增益：这次开机有效，MCU 读回来对")
check("总线上有 15 个舵机；少了 12 号；多了 1 号" in log, "查总线：看出 12 号换成了 1 号")
check("13 号已经有舵机了" in log, "改成有人用的号：不做，不问人")
check("1 号舵机改成了 12 号" in log and "改号 1 → 12：好了" in mcu, "改号：按了键才做，MCU 改了，12 号回了话")
check("总线上有 15 个舵机，15 个都对" in log, "改完再查：15 个都对")
check("存进舵机了，断电也在" in log, "存增益：按了键，写进 EEPROM")
check("舵机保护开了，15 个都写进去了" in log, "开保护：按了键，15 个都写了")
check("12 号换了新舵机，记录重新开始" in log, "改成 12 号：这个关节的记录重新开始，旧的收起来")
try:
    book = json.load(open(f"{out}/servos.json"))["servos"]
except (OSError, ValueError, KeyError):
    book = None
check(book is not None and len(book) == 15, "舵机记录存在 app 的数据里（servos.json）")
if book:
    knee = book[3]["wear"]
    check(knee["torqued_s"] > 4 and knee["travel_rad"] > 0.5, f"13 号记了用力 {knee['torqued_s']:.0f} 秒、转了 {knee['travel_rad']:.1f} 弧度")
    old = book[2]["retired"]
    check(len(old) == 1 and old[0]["wear"]["torqued_s"] > 4 and book[2]["wear"]["torqued_s"] < 1, "12 号：旧的那份收起来了，新的从 0 记")
again = open(f"{out}/again.log").read()
import re
m = re.search(r"15 个舵机都好，用力最久的 (\d+) 秒", again)
check(m is not None and int(m.group(1)) >= 5, f"重启以后问舵机记录：还是上次的数（{m.group(0) if m else '没找到'}）")
check("panicked" not in log + again, "没崩")
sys.exit(1 if fail else 0)
PY
