#!/usr/bin/env bash
# 被拿起来：仿真里一只手在走路时、站着时各提起鸭子一次，再放回地上。看腿停没停、放下后接不接着动。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/pickup.sh
#   VIDEO=/tmp/pickup.mp4 sim/vibeduck/pickup.sh   顺便录视频（要 ffmpeg）
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/pickup; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 32 --lift 8,11 --lift 20,23 \
  --trace "$PWD/../../$OUT/trace.jsonl" ${VIDEO:+--video "$VIDEO"}) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/pickup.txt --db :memory: 2>&1 \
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
def during(t0, t1):
    return [r for r in rows if t0 <= r["t"] < t1]
for n, (t0, t1) in enumerate([(8, 11), (20, 23)], 1):
    held = during(t0 + 1.0, t1)
    fast = max(r["legs_dq"] for r in held)
    check(fast < 0.1, f"第 {n} 次：拿起来 1 秒以后腿停了（腿的关节最快 {fast:.2f} 弧度/秒）")
check(log.count("被拿起来了") == 2, f"认出两次拿起来（{log.count('被拿起来了')} 次）")
check(log.count("放回地上了") == 2, f"认出两次放回地上（{log.count('放回地上了')} 次）")
check("被拿着，放回地上再动" in log, "拿着时说「往前走」：不走，说放回地上再动")
after = during(12, 19.5)
walked = max(r["x"] for r in after) - min(r["x"] for r in after)
check(walked > 0.1, f"放回地上以后又能走：走了 {walked:.2f} 米")
check("摔了" not in log, "一次都没摔")
sys.exit(1 if fail else 0)
PY
