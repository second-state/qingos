#!/usr/bin/env bash
# 轮滑（XGO 的 Roller mode）对着仿真走一遍。仿真里换成带轮子的身体（mcu.py --kind roller）。跑两段：
# XGO 的轮滑策略：前进是蹬多大劲（正的蹬、0 滑、负的刹），转向是要朝的航向差。app 蹬完自己刹住。
# 一、地上：说「轮滑模式」，往前滑 4 秒，刹住；边滑边往左转、再往右转；原地转、退、横着挪、坐下不做；说「走路模式」换回去。
# 二、桌上，前面 1 米是桌边：一次次叫它往前滑，到边上刹住，不掉下去。
# 调用从控制台的 /api/call 进（和手机端一样）。假模型。要先跑过 sim/vibeduck/get.sh。约一分钟。
#
#   sim/vibeduck/skate.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/skate; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 10 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d "$1"; }
walk() { call "{\"tool\":\"duck.walk\",\"args\":{\"vx\":$1,\"vy\":$2,\"turn\":$3,\"secs\":$4}}"; }
# 开一段：名字、仿真跑几秒、仿真多给的参数。
start() {
  (cd sim/vibeduck && exec uv run -q mcu.py --kind roller --secs "$2" "${@:3}" --trace "$PWD/../../$OUT/$1.jsonl") > "$OUT/$1.mcu.log" 2>&1 &
  SIM=$!
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$1.mcu.log" 2>/dev/null && break; sleep 0.5; done
  printf "sleep $(( $2 * 1000 - 3000 ))\n" > "$TMPDIR/say.txt"
  target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/say.txt" --db :memory: > "$OUT/$1.log" 2>&1 &
  QING=$!
  for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
  sleep 2
}
stop() {
  kill $QING 2>/dev/null; wait $QING 2>/dev/null
  kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
}
start floor 48
call '{"tool":"duck.skate","args":{"on":true}}' > "$OUT/on.json"; sleep 1
walk 0.2 0 0 4 > "$OUT/fwd.json"; sleep 6
walk 0.2 0 1 1.5 > "$OUT/left.json"; sleep 4
walk 0.2 0 -1 1.5 > "$OUT/right.json"; sleep 4
walk 0 0 0.25 6 > "$OUT/turn.json"
walk -0.2 0 0 3 > "$OUT/back.json"
walk 0 0.2 0 2 > "$OUT/side.json"
call '{"tool":"duck.sit","args":{}}' > "$OUT/sit.json"
call '{"tool":"duck.skate","args":{"on":false}}' > "$OUT/off.json"
stop
start table 40 --table 1.0,0.5
call '{"tool":"duck.skate","args":{"on":true}}' >/dev/null; sleep 1
# 一次只蹬 1.5 秒：叫几次，滑到桌边。到边上以后再叫是不滑。
for i in 1 2 3 4 5 6 7 8; do walk 0.2 0 0 4 > "$OUT/edge$i.json"; sleep 3.5; done
stop
python3 -I - "$OUT" <<'PY'
import json, math, sys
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
def err(name):
    return j(name).get("error") or ""
log = open(f"{out}/floor.log").read()
trace = [t for t in map(json.loads, open(f"{out}/floor.jsonl")) if not t["relaxed"]]
check(j("on").get("ok") and log.count("叫：打招呼") >= 2, "说「轮滑模式」：换了，叫两声")
# 第一段直着滑：转向以前（航向还没变过 20°）走得最远的地方。
yaw, y0 = [], 0.0
for t in trace:  # 航向接起来，不在 ±π 跳
    a = t["yaw"] + y0
    if yaw and a - yaw[-1] > math.pi: y0 -= 2 * math.pi; a -= 2 * math.pi
    if yaw and a - yaw[-1] < -math.pi: y0 += 2 * math.pi; a += 2 * math.pi
    yaw.append(a)
first = next((i for i, a in enumerate(yaw) if abs(a - yaw[0]) > math.radians(20)), len(trace))
straight = trace[:first]
far = max(t["x"] for t in straight)
check(0.15 < far < 0.6, f"叫它滑 4 秒：只蹬 1.5 秒，滑到 {far:.2f} 米")
end = straight[-1]["x"]
stopped = next(i for i in range(first) if trace[i]["x"] >= far - 0.01)  # 滑到头的那一刻
drift = math.degrees(max(abs(a - yaw[0]) for a in yaw[:stopped + 1]))
check(far - end < 0.15 and j("fwd").get("ok"), f"刹住了，没往后倒着滑（转向前 x = {end:.2f}）")
check(drift < 15, f"直着滑：航向偏了 {drift:.0f}°（刚蹬那一下偏的，不管航向也偏这么多）")
top = max(range(len(yaw)), key=lambda i: yaw[i])
left, back = math.degrees(yaw[top] - yaw[0]), math.degrees(yaw[top] - min(yaw[top:]))
check(j("left").get("ok") and left > 40, f"边滑边往左转：转了 {left:.0f}°")
check(j("right").get("ok") and back > 40, f"再往右转：转回 {back:.0f}°")
for name in ("turn", "back", "side"):
    check("只会往前滑" in err(name), f"{ {'turn': '原地转', 'back': '退', 'side': '横着挪'}[name] }：不做（{err(name)}）")
check("轮滑的时候不坐" in err("sit"), f"坐下：不做（{err('sit')}）")
check(j("off").get("ok") and "走路模式" in log, "说「走路模式」：换回去")
check(all(t["tilt"] < 30 for t in trace), f"一直没摔（最歪 {max(t['tilt'] for t in trace):.0f}°）")
log = open(f"{out}/table.log").read()
trace = [t for t in map(json.loads, open(f"{out}/table.jsonl")) if not t["relaxed"]]
refused = [i for i in range(1, 9) if "前面没地了" in (j(f"edge{i}").get("error") or "")]
check("前面没地了" in log or refused, f"桌上一次次往前滑：到边上不滑了（第 {refused[:1]} 次起不滑）")
far = max(t["x"] for t in trace)
check(far < 0.95 and all(t["z"] > 0.09 for t in trace), f"没掉下去，躯干离桌边 5 厘米以上（最远 x = {far:.2f} 米，桌边 1.0）")
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
