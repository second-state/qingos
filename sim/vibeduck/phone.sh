#!/usr/bin/env bash
# 手机端的设置对着仿真走一遍（ADR 0026）：像手机端一样从控制台的 /api/call 直接调能力，要确认的从 /api/key 按。
# 调参、查总线、校准零点（按确认、按取消）、全部停下时不做。要先跑过 sim/vibeduck/get.sh。约半分钟。
#
#   sim/vibeduck/phone.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/phone; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 34) > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 32000\n' > "$TMPDIR/idle.txt"
target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/idle.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 10 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d "$1"; }
for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
curl -s -N -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/events > "$OUT/events.txt" &
sleep 2
call '{"tool":"duck.tune"}' > "$OUT/tune-list.json"
call '{"tool":"duck.tune","args":{"name":"leg_smooth","value":"0.5"}}' > "$OUT/tune-set.json"
call '{"tool":"duck.tune","args":{"name":"leg_smooth","value":"2"}}' > "$OUT/tune-bad.json"
sleep 0.5; api "watch?app=duck" > "$OUT/watch.json"
call '{"tool":"duck.relax"}' > "$OUT/relax.json"
sleep 1
call '{"tool":"duck.servos"}' > "$OUT/scan.json"
sleep 1.5
call '{"tool":"duck.status"}' > "$OUT/status.json"
# 不可逆的：手机端等着，人在手机上按确认。问话出来以后再按：问之前按的不算。
(sleep 3; api key '{"which":"A"}' >/dev/null) &
call '{"tool":"duck.center","args":{"id":12}}' > "$OUT/center-yes.json"
sleep 1.5                                                                  # 一次只校准一个：等 12 号校准完
(sleep 3; api key '{"which":"C"}' >/dev/null) &
call '{"tool":"duck.center","args":{"id":13}}' > "$OUT/center-no.json"
api halt '{}' >/dev/null; sleep 0.5
call '{"tool":"duck.status"}' > "$OUT/halted.json"
api resume '{}' >/dev/null; sleep 0.5
call '{"tool":"duck.nope"}' > "$OUT/nope.json"
curl -s -o /dev/null -w '%{http_code}' -m 3 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d '{}' > "$OUT/empty.code"
kill $QING 2>/dev/null; wait $QING 2>/dev/null
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
log = open(f"{out}/qing.log").read()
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
rows = (j("tune-list").get("result") or {}).get("tune") or []
check(j("tune-list").get("ok") and len(rows) == 27 and all({"name", "now", "default", "min", "max", "what"} <= r.keys() for r in rows),
      "调参列出来：二十七个数，每个有现在的、默认的、范围、说明")
check(j("tune-set").get("ok") and j("tune-set").get("summary") == "leg_smooth 从 0.35 改成 0.5", f"改一个数：{j('tune-set').get('summary')}")
check(j("tune-bad").get("ok") is False and "0 到 0.9" in j("tune-bad").get("error", ""), f"出了范围：不改，说范围（{j('tune-bad').get('error')}）")
check((j("watch").get("watch") or {}).get("tune") == {"leg_smooth": 0.5}, "现况里看得到改过的数")
st = j("status").get("result") or {}
bus = st.get("bus") or []
check(j("scan").get("ok") and len(bus) == 15, f"放松以后查总线：15 个舵机都回话（{len(bus)} 个）")
check(j("center-yes").get("ok") and j("center-yes").get("summary") == "12 号舵机校准中位", f"校准 12 号，手机上按确认：做了（{j('center-yes').get('summary') or j('center-yes').get('error')}）")
check("duck.center · 12 号舵机校准中位" in log and "按了键" in log, "日志里记了谁按的键")
ev = [json.loads(l[5:]) for l in open(f"{out}/events.txt") if l.startswith("data:")]
asks = [e["card"] for e in ev if e.get("t") == "card" and e["card"].get("kind") == "ask"]
check(len(asks) == 2 and [o["key"] for o in asks[0]["options"]] == ["A", "C"] and asks[0]["title"] == "把 12 号舵机现在的位置存成中位",
      f"事件流里来了两张问话卡，手机端照它弹出来：{[a.get('title') for a in asks]}")
rings = [e["s"] for e in ev if e.get("t") == "ring"]
check("needsyou" in rings and rings[-1] != "needsyou", f"问完了灯环不再是「问」，手机端收起问话：{rings[-4:]}")
check(j("center-no").get("ok") is False and j("center-no").get("error") == "好，不做。", f"校准 13 号，手机上按取消：不做（{j('center-no')}）")
check(j("halted").get("ok") is False and "全部停下" in j("halted").get("error", ""), "全部停下了：手机上点的也不做")
check(j("nope").get("ok") is False and "没有「duck.nope」" in j("nope").get("error", ""), "没有这个能力：说没有")
check(open(f"{out}/empty.code").read() == "400", "没给能力名：400")
check("[guard] duck.tune · leg_smooth 从 0.35 改成 0.5" in log and "user:" in log.split("[guard] duck.tune", 1)[1].split("\n", 1)[0],
      "调参的那一行日志：人自己做的")
sys.exit(1 if fail else 0)
PY
