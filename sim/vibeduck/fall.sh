#!/usr/bin/env bash
# 摔倒：仿真里往前推倒一次、往旁边推倒一次。看是不是倒到一半就放软、落了地再爬起来、爬起来还能走。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/fall.sh
#   VIDEO=/tmp/fall.mp4 sim/vibeduck/fall.sh   顺便录视频（要 ffmpeg）
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/fall; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 32 --push 6,12,0 --push 16,0,10 \
  --trace "$PWD/../../$OUT/trace.jsonl" ${VIDEO:+--video "$VIDEO"}) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/fall.txt --db :memory: 2>&1 \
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
import math, re
sim = open(f"{out}/mcu.log").read()
relaxed = [(float(t), float(d)) for t, d in re.findall(r"([\d.]+) 秒  app 让舵机放松（歪 (\d+)°）", sim)]
for n, t0 in enumerate([6, 16], 1):
    limp = next((d for t, d in relaxed if t0 <= t < t0 + 1.5), None)
    check(limp is not None and limp < 90, f"第 {n} 次：倒地之前舵机就放松了（那时歪 {limp if limp is not None else '-'}°）")
    later = [r for r in rows if t0 + 6 <= r["t"] < t0 + 8]
    check(later and max(r["tilt"] for r in later) < 15, f"第 {n} 次：6 秒内爬起来站好了")
check(log.count("先放软") == 2, f"两次都先放软（{log.count('先放软')} 次）")
# 爬起来以后朝向多半变了，往前走不一定是 x：量平面上离开起点多远。运行时停了以后鸭子放松倒下，那段不算。
after = [r for r in rows if 23 <= r["t"] <= 31 and not r["relaxed"]]
walked = max(math.hypot(r["x"] - after[0]["x"], r["y"] - after[0]["y"]) for r in after) if after else 0
check(walked > 0.1, f"爬起来以后又能走：走了 {walked:.2f} 米")
sys.exit(1 if fail else 0)
PY
