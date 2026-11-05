#!/usr/bin/env bash
# 行为层（apps/duck/src/idle.rs）对着仿真走一遍：没人管时东张西望；闲逛开了自己走一小段；人一叫就停；再久坐下打盹。
# 说「自己玩」「别乱跑」开关闲逛。调参从控制台的 /api/call 改（和手机端一样），等的秒数调短。
# 每半秒从控制台读一次现况。假模型。要先跑过 sim/vibeduck/get.sh。约一分钟。
#
#   sim/vibeduck/idle.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/idle; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 70 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 1500\n自己玩吧\nsleep 1000\n别乱跑\nsleep 65000\n' > "$TMPDIR/say.txt"
target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/say.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 10 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d "$1"; }
tune() { call "{\"tool\":\"duck.tune\",\"args\":{\"name\":\"$1\",\"value\":\"$2\"}}" >/dev/null; }
# 读 $2 秒现况，每行前面是这一段的名字。
watch() {
  for _ in $(seq $(( $2 * 2 ))); do
    printf '%s\t%s\n' "$1" "$(api 'watch?app=duck' | tr -d '\n')" >> "$OUT/watch.tsv"
    sleep 0.5
  done
}
for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
sleep 3                                                     # 等两句话说完
tune idle_s 3; tune nap_s 60                                # 打盹从最后一次有人管数：先放长，别在闲逛时睡着
watch look 8                                                # 闲逛关着：只东张西望
tune wander_s 3
watch wander 12                                             # 闲逛开了：自己走一小段
call '{"tool":"duck.look","args":{"yaw":0.5}}' > "$OUT/look.json"
watch woke 2                                                # 人一叫：停下，头交回去
tune wander_s 0; tune nap_s 20
watch nap 24                                                # 再久：坐下打盹
call '{"tool":"duck.walk","args":{"vx":0.1,"secs":2}}' > "$OUT/walk.json"
watch up 3
kill $QING 2>/dev/null; wait $QING 2>/dev/null
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, math, sys
out = sys.argv[1]
log = open(f"{out}/qing.log").read()
rows = {}
for line in open(f"{out}/watch.tsv"):
    name, body = line.rstrip("\n").split("\t", 1)
    try:
        rows.setdefault(name, []).append(json.loads(body).get("watch") or {})
    except ValueError:
        pass
def j(name):
    try:
        return json.load(open(f"{out}/{name}.json"))
    except (OSError, ValueError):
        return {}
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
idle = lambda name: [r.get("idle") for r in rows.get(name, [])]
heads = lambda name: [(r.get("doing") or {}).get("head") or [0, 0, 0, 0] for r in rows.get(name, [])]
left = lambda name: [(r.get("command") or {}).get("secs_left", 0) for r in rows.get(name, [])]
check("duck.play · 好，没人管时我自己转转" in log and "duck.play · 好，不乱跑了" in log, "说「自己玩」「别乱跑」：开关闲逛")
look = idle("look")
check("东张西望" in look and "闲逛" not in look, f"没人管 3 秒：东张西望，不走（{sorted(set(map(str, look)))}）")
yaws = [h[2] for h in heads("look")]
check(max(yaws, default=0) > 0.1 and min(yaws, default=0) < -0.1, f"头左右都看了（{min(yaws, default=0):.2f} 到 {max(yaws, default=0):.2f}）")
check(all(s == 0 for s in left("look")), "闲逛关着：没走")
check("闲逛" in idle("wander") and any(s > 0 for s in left("wander")), "闲逛开了：自己走一小段")
woke = rows.get("woke", [])
check(j("look").get("ok") and woke and (woke[0].get("command") or {}).get("secs_left", 1) == 0, "人一叫：闲逛的那段停下")
check(woke and woke[-1].get("idle") is None and heads("woke")[-1][2] == 0.5, f"一秒以后头听人的（{heads('woke')[-1:]}）")
nap = rows.get("nap", [])
check(nap and nap[-1].get("idle") == "打盹" and (nap[-1].get("command") or {}).get("task") == "Sit", "再久：坐下打盹")
check(nap and heads("nap")[-1][1] > 0.3, f"打盹低着头（{heads('nap')[-1:]}）")
check("没人管，坐下打盹" in log, "日志里记了一行")
check(j("walk").get("ok") and "站起来" in (j("walk").get("summary") or ""), f"叫它走：先站起来（{j('walk').get('summary') or j('walk').get('error')}）")
check(rows.get("up") and rows["up"][-1].get("idle") is None, "醒了：头交回去")
# 运行时关了以后舵机放松、软下去，那段不看。
trace = [t for t in map(json.loads, open(f"{out}/trace.jsonl")) if not t["relaxed"]]
check(trace and all(t["tilt"] < 30 for t in trace), f"用着力时一直没摔（最歪 {max((t['tilt'] for t in trace), default=0):.0f}°）")
check("摔了" not in log and "要摔了" not in log, "日志里没摔")
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
