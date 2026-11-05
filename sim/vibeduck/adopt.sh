#!/usr/bin/env bash
# 换舵机自己认：关机换了 12 号舵机，新的是出厂的 1 号，再开机。
# 鸭子开机不用力，自己查总线、把 1 号改成 12 号、12 号的记录重新开始。人不说话、不按键。
# 再查一遍 15 个都对，站起来能走。鸭子放松着时拔、插舵机，走的也是这一条（单元测试里有）。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/adopt.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/adopt; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 30 --swap 12 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/adopt.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
cp "$TMPDIR/qing-data/duck/servos.json" "$OUT/servos.json" 2>/dev/null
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
check("开机时 12 号舵机没回话：先不用力" in log, "开机时少了 12 号：不用力")
check("12 号舵机换了新的，我把它从 1 号改成 12 号" in log, "鸭子自己看出来，告诉人")
check("改号 1 → 12：好了" in mcu and mcu.count("改号") == 1, "MCU 改了一次号，人没说话、没按键")
check("12 号换了新舵机，记录重新开始" in log, "12 号的记录重新开始")
check("总线上有 15 个舵机，15 个都对" in log, "再查一遍：15 个都对")
try:
    book = json.load(open(f"{out}/servos.json"))["servos"]
except (OSError, ValueError, KeyError):
    book = None
check(book is not None and len(book[2]["retired"]) == 1 and all(not s["retired"] for i, s in enumerate(book) if i != 2),
      "存下来的记录：只有 12 号收起来一份旧的")
check("我不自己改号" not in log and "panicked" not in log, "没有猜不准的时候，没崩")
rows = [json.loads(l) for l in open(f"{out}/trace.jsonl")]
# 运行时停了以后仿真还在跑，鸭子又放松倒下：只看最后一段用力的。
on = [r for r in rows if not r["relaxed"] and r["t"] > 10]
walked = max(r["x"] for r in on) - min(r["x"] for r in on) if on else 0
check(walked > 0.1 and on[-1]["tilt"] < 30, f"认上以后站起来、往前走了 {walked:.2f} 米，最后没倒着")
sys.exit(1 if fail else 0)
PY
