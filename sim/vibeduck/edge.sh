#!/usr/bin/env bash
# 测距：前面 VL53L1X 斜 30° 朝前下方，后面 VL6180X 斜 60° 朝后下方。跑两段。
# 一、鸭子站在 0.5 米高的桌上，前面 0.4 米、后面 0.3 米是桌边。叫它后退：退到后面的边自己停下，再叫不退。
#     叫它往前走：走到边上自己停下，再叫不走、不翻。再开闲逛：闲逛有斜着走的，到边上掉头，半分钟不掉下去。
# 二、鸭子站在地上，前面 0.4 米有一个 12 厘米高的箱子。叫它往前走：到箱子前面停下，不撞上。
# 假模型。要先跑过 sim/vibeduck/get.sh。约两分钟。
#
#   sim/vibeduck/edge.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/edge; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
# 跑一段：名字、仿真跑几秒、说的话、仿真多给的参数。
run() {
  (cd sim/vibeduck && exec uv run -q mcu.py --secs "$2" "${@:4}" --trace "$PWD/../../$OUT/$1.jsonl") > "$OUT/$1.mcu.log" 2>&1 &
  SIM=$!
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$1.mcu.log" 2>/dev/null && break; sleep 0.5; done
  timeout $(( $2 + 2 )) target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script "sim/vibeduck/$3" --db :memory: 2>&1 \
    | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/$1.log"
  kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
}
run table 75 edge.txt --table 0.4,0.3
run box 16 box.txt --box 0.4
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def load(name):
    log = open(f"{out}/{name}.log").read()
    trace = [t for t in map(json.loads, open(f"{out}/{name}.jsonl")) if not t["relaxed"]]
    return log, trace
def mean(xs):
    xs = [x for x in xs if x is not None]
    return sum(xs) / len(xs) if xs else 0
log, trace = load("table")
check("前面的测距来了" in log and "后面的测距来了" in log, "运行时收到两个测距")
f, b = mean(t["front_mm"] for t in trace[:20]), mean(t["back_mm"] for t in trace[:20])
check(160 <= f <= 215 and 95 <= b <= 130, f"站着量到桌面：前面约 190、后面约 110 毫米（{f:.0f}、{b:.0f}）")
check("后面没地了：停下" in log, "后退到边上：自己停下")
back = min(t["x"] for t in trace if t["t"] < 10)
check(-0.3 < back < -0.1, f"停在后面的桌边以内（躯干最远 x = {back:.2f} 米，桌边 -0.3）")
check("后面没地了，不往后退" in log, "再叫后退：不退")
check("前面没地了：停下" in log, "往前走到边上：自己停下")
far = max(t["x"] for t in trace if t["t"] < 25)
check(0.1 < far < 0.4, f"停在前面的桌边以内（躯干最远 x = {far:.2f} 米，桌边 0.4）")
check("前面没地了，不往前走" in log, "再叫往前走：不走")
check("前面没地了，不翻" in log, "叫它翻跟头：不翻")
turns = log.count("闲逛时前面没地了：掉头")
check(turns >= 1, f"闲逛到边上：掉头（{turns} 次）")
check(all(t["z"] > 0.09 for t in trace), f"一直在桌上站着（躯干最低 {min(t['z'] for t in trace):.3f} 米）")
check(-0.3 < min(t["x"] for t in trace) and max(t["x"] for t in trace) < 0.4,
      f"一直没过桌边（躯干 x 在 {min(t['x'] for t in trace):.2f} 到 {max(t['x'] for t in trace):.2f}）")
check("摔了" not in log and "panicked" not in log, "没摔、没崩")
log, trace = load("box")
check("前面有东西：停下" in log, "往前走到箱子前面：自己停下")
far = max(t["x"] for t in trace)
check(0.1 < far < 0.32, f"没撞上箱子（躯干最远 x = {far:.2f} 米，箱子在 0.4）")
check("前面有东西，不往前走" in log, "再叫往前走：不走")
check("摔了" not in log and "panicked" not in log, "没摔、没崩")
sys.exit(1 if fail else 0)
PY
