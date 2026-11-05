#!/usr/bin/env bash
# 跑到没电对着仿真走一遍：电池从 7.6 伏起、一分钟掉 3 伏，scripts/duck-drain.py 随机叫它走、转、坐、站，
# 一秒记一行，到鸭子说「电快没了」停。看脚本停得下来、记得全、算得出过两条线的时刻。
# 仿真的电池只按时间掉，走路时不会更低：走着和站着的差在这里量不出来，要到真鸭子上量。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/drain.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/drain; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 50 --volts 7.6 --drain 3 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 48000\n' > "$TMPDIR/idle.txt"
target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/idle.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 40); do curl -s -m 1 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/state >/dev/null && break; sleep 0.25; done
sleep 2
QING_HOST=127.0.0.1:8099 QING_CODE=4821 python3 -I scripts/duck-drain.py --every 1 --act 3 --max-min 0.75 --seed 1 \
  --out "$OUT/drain.csv" > "$OUT/drain.log" 2>&1
kill $QING 2>/dev/null; wait $QING 2>/dev/null
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import csv, json, math, sys
out = sys.argv[1]
rows = list(csv.DictReader(open(f"{out}/drain.csv")))
said = open(f"{out}/drain.log").read()
trace = [json.loads(l) for l in open(f"{out}/trace.jsonl")]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
check("鸭子说电快没了，停" in said, "到鸭子说电快没了，脚本自己停")
check(len(rows) >= 10 and all(r["电池伏"] for r in rows[2:]), f"一秒一行，电池电压都有（{len(rows)} 行）")
v = [float(r["电池伏"]) for r in rows if r["电池伏"]]
check(v[0] - v[-1] > 0.8, f"电压一直往下掉：{v[0]} → {v[-1]} 伏")
check("第一次到 7.0 伏（电量低）：第" in said and "第一次到 6.6 伏（电快没了）：第" in said, "算出到两条线的时刻")
check("走路时比旁边站着坐着的低" in said, "量得出走路时电压低多少（仿真里接近 0）")
check(len({r["要它做的"] for r in rows} - {""}) >= 4, "叫它做了几种不同的事")
walked = sum(math.hypot(b["x"] - a["x"], b["y"] - a["y"]) for a, b in zip(trace, trace[1:]))
check(walked > 0.3, f"真走了：走了 {walked:.2f} 米")
check("panicked" not in open(f"{out}/qing.log").read(), "没崩")
print("   " + said.split("== 跑到没电")[-1].strip().replace("\n", "\n   "))
sys.exit(1 if fail else 0)
PY
