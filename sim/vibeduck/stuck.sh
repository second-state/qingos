#!/usr/bin/env bash
# 爬不起来：仿真里推倒，卡住（mcu.py --pin：整个身体不动，卡在沙发底下那样）。看是不是一次最多爬 8 秒、
# 没站好放软歇一下再爬；爬三次没起来就不爬了，放软、喊一声人；没人动它就一直等着；松开了，有人拨它一下，再爬，站起来。
# 假模型。要先跑过 sim/vibeduck/get.sh。约一分十秒。
#
#   sim/vibeduck/stuck.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/stuck; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
# 第 6 秒推倒，7.5 秒卡住。第三次没爬起来是 40 秒左右，之后卡着等 12 秒。
# 52 秒松开：身体不动，要有人碰它。53 秒往旁边拨一下（15 牛，0.15 秒）。
# 不用 --lift：手拿着放软的身体，仿真会算飞（五遍五遍都报 Nan）。往下按不行：躺着往下按，力都给了地，加速度计只差 3。
(cd sim/vibeduck && exec uv run -q mcu.py --secs 68 --push 6,12,0 --pin 7.5,52 --push 53,0,15 \
  --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 66000\n' > "$TMPDIR/say.txt"
timeout 80 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script "$TMPDIR/say.txt" --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
rows = [json.loads(l) for l in open(f"{out}/trace.jsonl")]
log = open(f"{out}/qing.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def span(t0, t1):
    return [r for r in rows if t0 <= r["t"] < t1]
check("第 1 次没爬起来" in log and "第 2 次没爬起来" in log, "爬了没站好：歇一下再爬，两次")
check("爬了 3 次没起来" in log and "叫：喊人" in log, "第三次也没起来：不爬了，喊人")
# 歇着、等人时舵机放松。舵机出的力（effort 是累加的）几乎不涨。
wait = span(42, 52)
check(wait and all(r["relaxed"] for r in wait), "没人动它：一直放松着等，不再爬")
grow = wait[-1]["effort"] - wait[0]["effort"] if wait else 99
push = span(10, 14)
push_grow = push[-1]["effort"] - push[0]["effort"] if push else 0
check(grow < 0.05 * push_grow, f"等人时舵机不出力：10 秒 {grow:.2f}，爬的时候 4 秒 {push_grow:.2f}")
rested = [r["relaxed"] for r in span(8, 46)]
check(any(rested[i] and not rested[i - 1] for i in range(1, len(rested))) and not all(rested), "爬着出力、歇着放松，换着来")
again = span(54, 57)
check(log.count("有人动了我：再爬一次") >= 1 and again and not all(r["relaxed"] for r in again), "有人拨了它：再爬，舵机用力")
end = span(60, 66)
check(end and max(r["tilt"] for r in end) < 15 and not any(r["relaxed"] for r in end), "站起来了")
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
