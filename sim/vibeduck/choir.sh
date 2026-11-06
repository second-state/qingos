#!/usr/bin/env bash
# 一起唱（ADR 0029）对着仿真走一遍：一台机器上起三只鸭子（三个仿真、三个运行时、各自的数据目录），
# 走局域网组播（只走本机、换了端口，不和真鸭子串）。仿真里没有喇叭：看日志里每只「唱：」的时刻。
# 一、B、C 开「一起唱」，A 不开。对 A 说叫大家一起唱《两只老虎》：A 第 1 声部，B、C 第 2、3 声部，
#     各晚两小节（4 秒）进。A 先叫一声，B、C 各应一声。
# 二、C 关掉。A 再叫唱《小星星》：只有 B 跟着唱，C 不应。
# 调用从控制台的 /api/call 进（和手机端一样）。假模型。要先跑过 sim/vibeduck/get.sh。约一分半。
#
#   sim/vibeduck/choir.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/choir; rm -rf "$OUT"; mkdir -p "$OUT"
ROOT=$(mktemp -d)
# 只走本机（lo0），换一个端口：不和真鸭子、别的仿真串，开发机的 Wi‑Fi 断了也不影响。
export QING_LAN_PORT=$(( 20000 + $$ % 20000 )) QING_LAN_IF=127.0.0.1 QING_CODE=4821
PIDS=()
trap 'kill ${PIDS[@]} 2>/dev/null; rm -rf "$ROOT"' EXIT
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' "http://127.0.0.1:$1/api/call" -d "$2"; }
# 起一只：名字、MCU 的口、控制台的口。各自的 TMPDIR（数据目录）和配置。
duck() {
  local name=$1 mcu=$2 web=$3
  mkdir -p "$ROOT/$name"
  sed "s/127.0.0.1:7600/127.0.0.1:$mcu/; s/127.0.0.1:8099/127.0.0.1:$web/" sim/vibeduck/stick.toml > "$ROOT/$name/qing.toml"
  (cd sim/vibeduck && exec uv run -q mcu.py --port "$mcu" --secs 80 --trace "$PWD/../../$OUT/$name.jsonl") > "$OUT/$name.mcu.log" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$name.mcu.log" 2>/dev/null && break; sleep 0.5; done
  printf 'sleep 75000\n' > "$ROOT/$name/say.txt"
  TMPDIR="$ROOT/$name" target/debug/qing --config "$ROOT/$name/qing.toml" --app apps/duck \
    --script "$ROOT/$name/say.txt" --db :memory: > "$OUT/$name.log" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 40); do curl -s -m 1 -H 'X-Qing-Code: 4821' "http://127.0.0.1:$web/api/state" >/dev/null && break; sleep 0.25; done
  # 声音种子按开机那一秒算：隔开一秒多，三只的声音、id 才不一样。
  sleep 1.5
}
duck A 7611 8111
duck B 7612 8112
duck C 7613 8113
sleep 2
# 每只第一次「唱：」出现的时刻（毫秒），在后台记。
python3 -I - "$OUT" > "$OUT/sang.json" <<'PY' &
import json, sys, time
out = sys.argv[1]
seen, end = {}, time.time() + 40
while time.time() < end and len(seen) < 3:
    for d in "ABC":
        if d not in seen and "唱：《两只老虎》" in open(f"{out}/{d}.log").read():
            seen[d] = time.time()
    time.sleep(0.02)
print(json.dumps(seen))
PY
WATCH=$!
call 8112 '{"tool":"duck.choir","args":{"on":true}}' > "$OUT/b-on.json"
call 8113 '{"tool":"duck.choir","args":{"on":true}}' > "$OUT/c-on.json"
call 8111 '{"tool":"duck.choir_call","args":{"song":"两只老虎"}}' > "$OUT/call1.json"
call 8111 '{"tool":"duck.choir_call","args":{}}' > "$OUT/call1b.json"
wait $WATCH
call 8113 '{"tool":"duck.choir","args":{"on":false}}' > "$OUT/c-off.json"
call 8111 '{"tool":"duck.hush","args":{}}' >/dev/null
call 8112 '{"tool":"duck.hush","args":{}}' >/dev/null
call 8111 '{"tool":"duck.choir_call","args":{"song":"小星星"}}' > "$OUT/call2.json"
sleep 7
curl -s -H 'X-Qing-Code: 4821' 'http://127.0.0.1:8112/api/watch?app=duck' > "$OUT/b-watch.json"
kill ${PIDS[@]} 2>/dev/null; wait 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def j(name):
    try:
        return json.load(open(f"{out}/{name}.json"))
    except (OSError, ValueError):
        return {}
log = {d: open(f"{out}/{d}.log").read() for d in "ABC"}
def part(d):
    for line in log[d].splitlines():
        if "一起唱《两只老虎》：我第" in line:
            return int(line.split("第")[-1].split()[0])
check(j("call1").get("ok") and "一起唱《两只老虎》：3 只" in log["A"], "A 当指挥叫，三只都来了")
check("正在叫" in json.dumps(j("call1b"), ensure_ascii=False), "叫着的时候再叫：等一下")
check(log["A"].count("叫：打招呼") >= 2, "A 先叫一声（连上时一次，叫大家时一次）")
check(all("应了" in log[d] and "叫：叫一声" in log[d] for d in "BC"), "B、C 各应一声")
parts = sorted([part("B"), part("C")], key=lambda p: p or 0)
check(parts == [2, 3], f"B、C 是第 2、3 声部（{parts}）")
sang = j("sang")
if len(sang) == 3:
    by = {1: sang["A"], part("B"): sang["B"], part("C"): sang["C"]}
    d2, d3 = by[2] - by[1], by[3] - by[1]
    check(abs(d2 - 4) < 0.2 and abs(d3 - 8) < 0.2, f"各晚两小节进：第 2 声部晚 {d2:.2f} 秒，第 3 声部晚 {d3:.2f} 秒（该 4、8）")
else:
    check(False, f"三只都唱了（只有 {sorted(sang)}）")
check(j("c-off").get("ok") and j("call2").get("ok"), "C 关掉，A 再叫")
b2 = "一起唱《小星星》：我第 2 声部" in log["B"]
c2 = "小星星" not in log["C"] and log["C"].count("应了") == 1
check(b2 and c2 and "一起唱《小星星》：2 只" in log["A"], "只有 B 跟着唱《小星星》，C 不应")
check(all(f"[lan] duck 发了" in log[d] for d in "ABC"), "发了的都记了日志")
check((j("b-watch").get("watch") or {}).get("choir") is True, "现况里看得到开关（手机端用）")
check(not any("panicked" in l for l in log.values()), "没崩")
sys.exit(1 if fail else 0)
PY
