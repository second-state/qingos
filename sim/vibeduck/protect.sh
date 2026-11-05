#!/usr/bin/env bash
# 鸭子的保护对着仿真跑两遍：电池掉电、舵机发热。仿真当 MCU（mcu.py 的 --volts --drain --hot），假模型只走意图。
# 要对上：
#   电池：低于 7.0 伏推卡提醒、翻跟头不做；低于 6.6 伏推卡、先坐下再放松，之后不走。
#   发热：12 号舵机到 60°C，鸭子 app 推卡、坐下放松（MCU 那道 65°C 用不上）；不走；凉到 50°C 以下又能走。
# 阈值在 apps/duck/src/control.rs 开头。要先跑过 sim/vibeduck/get.sh。约一分半。
#
#   sim/vibeduck/protect.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/protect; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT

run() {  # run <名字> <仿真的参数>，说的话从标准输入来
  local name=$1; shift
  cat > "$OUT/$name.txt"
  (cd sim/vibeduck && exec uv run -q mcu.py --secs 34 --trace "$PWD/../../$OUT/$name.jsonl" "$@") > "$OUT/$name-mcu.log" 2>&1 &
  SIM=$!
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$name-mcu.log" 2>/dev/null && break; sleep 0.5; done
  timeout 60 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script "$OUT/$name.txt" --db :memory: 2>&1 \
    | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/$name.log"
  kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
}

# 电池从 7.15 伏起，一分钟掉 1.5 伏：约 8 秒到「电量低」，约 24 秒到「电快没了」。
run battery --volts 7.15 --drain 1.5 <<'TXT'
sleep 2000
往前走 10 秒
sleep 10000
翻跟头
sleep 1000
往前走 15 秒
sleep 14000
往前走
sleep 4000
TXT
# 12 号舵机用着力时一秒热 2°C，从 40°C 起：约 10 秒到 60°C；放松后一秒凉 1°C，约 22 秒凉到 50°C。
run hot --hot 12 <<'TXT'
sleep 2000
往前走 10 秒
sleep 12000
往前走
sleep 14000
往前走
sleep 4000
TXT

python3 -I - "$OUT" <<'PY'
import json, math, sys
out = sys.argv[1]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def load(name):
    return [json.loads(l) for l in open(f"{out}/{name}.jsonl")], open(f"{out}/{name}.log").read(), open(f"{out}/{name}-mcu.log").read()
def moved(rows, t0, t1):
    w = [r for r in rows if t0 <= r["t"] <= t1]
    return math.hypot(w[-1]["x"] - w[0]["x"], w[-1]["y"] - w[0]["y"]) if len(w) > 1 else 0.0

rows, log, sim = load("battery")
check("电量低（" in log, "电池：低于 7.0 伏推卡提醒")
low = next((r["t"] for r in rows if r["relaxed"] and r["volts"] < 6.6), None)
check("电量低，翻跟头和踢球先不做" in log and max(r["tilt"] for r in rows if r["t"] < (low or 99)) < 60,
      "电池：电量低时不翻跟头")  # 放松以后会软下去歪倒，不算
check("电快没了（" in log, "电池：低于 6.6 伏推卡")
check(low is not None and min(r["z"] for r in rows if r["t"] <= low) < 0.12, "电池：先坐下，再放松")
# 放松后头 2 秒会软下去、歪倒，滑 5 厘米左右，那不是走。从 2 秒以后量。
check("电快没了，先充电" in log and moved(rows, (low or 99) + 2, 99) < 0.02, "电池：没电以后叫它走也不走")

rows, log, sim = load("hot")
check("12 号舵机太热（6" in log, "发热：12 号舵机到 60°C，推卡")
check("太热：放松" not in sim, "发热：鸭子 app 先歇了，MCU 那道 65°C 没用上")
check("舵机太热，歇一会儿再动" in log, "发热：歇着时叫它走也不走")
check("舵机凉下来了" in log and moved(rows, 30, 34) > 0.1, "发热：凉下来以后又能走")
sys.exit(1 if fail else 0)
PY
