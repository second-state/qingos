#!/usr/bin/env bash
# 鸭子 app 对着仿真跑一遍（ADR 0021 第 2 步）：仿真当 MCU，运行时按 e2e.txt 说话，再看身体做到了没有。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约一分钟。
#
#   sim/vibeduck/e2e.sh            跑一遍，打出每一项过没过
#   VIDEO=/tmp/duck.mp4 sim/vibeduck/e2e.sh   顺便录视频（要 ffmpeg）
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/e2e; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 80 --trace "$PWD/../../$OUT/trace.jsonl" ${VIDEO:+--video "$VIDEO"}) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 90 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/e2e.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
sleep 1.5  # 运行时退出了：MCU 0.5 秒后该放松
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, math, sys
out = sys.argv[1]
rows = [json.loads(l) for l in open(f"{out}/trace.jsonl")]
log = open(f"{out}/qing.log").read()
on = [r for r in rows if r["targets"] > 0 and not r["relaxed"]]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
yaw = [r["yaw"] for r in on if r["tilt"] < 30]  # 翻跟头时朝向乱跳，不算
turned = sum(abs((b - a + math.pi) % (2 * math.pi) - math.pi) for a, b in zip(yaw, yaw[1:]))
sat = [r["z"] for r in on if r["tilt"] < 30]
last = on[-1]["t"] if on else 0
tail = [r for r in on if r["t"] > last - 2.5]
check(max(math.hypot(r["x"], r["y"]) for r in on) > 0.25, "往前走：走出去 0.25 米以上")
check(turned > 0.8, f"左转：一共转了 {math.degrees(turned):.0f}°")
check(min(sat) < 0.10, f"坐下：躯干最低 {min(sat):.3f} 米")
check(max(r["tilt"] for r in on) > 150, f"翻跟头：最多歪 {max(r['tilt'] for r in on):.0f}°")
check("摔了" not in log, "一次都没摔")
check("被拿起来了" not in log, "走、转、坐、翻都没当成被拿起来")
check(tail and math.hypot(tail[-1]["x"] - tail[0]["x"], tail[-1]["y"] - tail[0]["y"]) < 0.05,
      "全部停下：「往前走 10 秒」半路停住了")
check("舵机在用力" in log and '"id":12}，确认吗' not in log, "用着力时校准：不问人，直接说先放松")
check("10 号舵机中位校准好了" in log, "放松以后校准 10 号舵机：按了键才做，MCU 回了好了")
check(rows[-1]["relaxed"], "运行时退出之后，MCU 让舵机放松")
sys.exit(1 if fail else 0)
PY
