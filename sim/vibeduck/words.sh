#!/usr/bin/env bash
# 命令词对着仿真走一遍（ADR 0024）：认命令词的芯片还没接上，从控制台的 /api/word 进来，和芯片认出来的走同一条路。
# 要先跑过 sim/vibeduck/get.sh。约半分钟。
#
#   sim/vibeduck/words.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/words; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 30 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 28000\n' > "$TMPDIR/idle.txt"
target/debug/qing --config sim/vibeduck/words.toml --app apps/duck --script "$TMPDIR/idle.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 1 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
word() { api word "{\"word\":\"$1\"}" >/dev/null; }
for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
sleep 2
word 往前走; sleep 5                      # 往前走（默认 3 秒）
word 往前走; sleep 1; word 全部停下; sleep 3  # 走着说全部停下：停住
word 往前走; sleep 5                      # 停着时说命令词：继续，接着走
word 别往前走; sleep 3                    # 不在词表里的：不动
kill $QING 2>/dev/null; wait $QING 2>/dev/null
sleep 1; kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, math, sys
out = sys.argv[1]
rows = [r for r in map(json.loads, open(f"{out}/trace.jsonl")) if r["targets"] > 0 and not r["relaxed"]]
log = open(f"{out}/qing.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
step = [(a["t"], math.hypot(b["x"] - a["x"], b["y"] - a["y"])) for a, b in zip(rows[::5], rows[5::5])]
segs, cur = [], None
for t, d in step:
    if d > 0.02:
        cur = [cur[0] if cur else t, t + 0.5, (cur[2] if cur else 0) + d]
    elif cur:
        segs.append(cur); cur = None
if cur: segs.append(cur)
print("   走的几段（开始、结束、米）：", [[round(x, 2) for x in s] for s in segs])
check(len(segs) == 3, "走了三段：往前走、停住的那段、继续以后那段；「别往前走」不动")
check(len(segs) > 0 and segs[0][1] - segs[0][0] >= 2.5 and segs[0][2] > 0.15, "「往前走」：走了 3 秒左右，0.15 米以上")
check(len(segs) > 1 and segs[1][1] - segs[1][0] <= 2.0, "走着说「全部停下」：2 秒内停住")
check(len(segs) > 2 and segs[2][2] > 0.15, "停着时说「往前走」：接着走")
check("摔了" not in log, "一次都没摔")
check("命令词「别往前走」对不上本地能力" in log, "不在词表里的命令词写一行日志")
sys.exit(1 if fail else 0)
PY
