#!/usr/bin/env bash
# 调参不用重编：说「调参 名字 改成 值」当场改、马上存。出了范围、线的先后不对，不改。
# 三条电压线抬到仿真电池（8.0 伏）以上，鸭子马上说电快没了、坐下：改的数当场用上了。
# 再起一次运行时，问「调参」：上次改的还在（app 数据里的 tune.json）。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约四十秒。
#
#   sim/vibeduck/tune.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/tune; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 40) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 50 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/tune.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
cp "$TMPDIR/qing-data/duck/tune.json" "$OUT/tune.json" 2>/dev/null
printf 'sleep 1500\n调参\nsleep 500\n' > "$TMPDIR/again.txt"
timeout 20 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script "$TMPDIR/again.txt" --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/again.log"
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
log, again = open(f"{out}/qing.log").read(), open(f"{out}/again.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
check("参数都是默认的" in log, "开头问「调参」：都是默认的")
check("leg_smooth 要在 0 到 0.9 之间" in log, "出了范围：不改")
check("cool_c 要比 hot_c 低" in log, "温度的线先后不对：不改")
check("leg_smooth 从 0.35 改成 0.5" in log, "改平滑：当场改")
check("empty_v 从 6.6 改成 8.1" in log and "电快没了（8.0 伏）" in log, "三条电压线抬上去：鸭子马上说电快没了")
try:
    saved = json.load(open(f"{out}/tune.json"))
except (OSError, ValueError):
    saved = None
check(saved == {"leg_smooth": 0.5, "back_v": 8.4, "low_v": 8.3, "empty_v": 8.1}, f"tune.json 只存改过的：{saved}")
check("改过的：back_v = 8.4，empty_v = 8.1，leg_smooth = 0.5，low_v = 8.3" in again, "重启以后问「调参」：上次改的还在")
check("调参跳过了" not in log + again and "panicked" not in log + again, "没跳过、没崩")
sys.exit(1 if fail else 0)
PY
