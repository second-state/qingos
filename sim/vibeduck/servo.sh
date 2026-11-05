#!/usr/bin/env bash
# 舵机工具：仿真里 12 号舵机换成了新的（总线上是 1 号）。查总线、改号、改增益、设保护，看 app 和 MCU 两头。
# 假模型，说的话只走意图。仿真的舵机只有寄存器，改了不影响身体。要先跑过 sim/vibeduck/get.sh。约半分钟。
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
(cd sim/vibeduck && exec uv run -q mcu.py --secs 30 --swap 12) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/servo.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import sys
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
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
