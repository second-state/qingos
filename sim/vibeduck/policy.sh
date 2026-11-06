#!/usr/bin/env bash
# 策略是文件（ADR 0028）对着仿真走一遍：开机从 assets/ 读策略；传一个新的走路策略上去、用它、还能走；
# 传一个坏的，不换；重启时传来的坏了，用原来的；退回原来的。
# 传文件走控制台的 /api/apps/file，换策略走 /api/call（scripts/duck-policy.sh，和开发机上换真鸭子一样）。
# 假模型。要先跑过 sim/vibeduck/get.sh。约一分半。
#
#   sim/vibeduck/policy.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -f apps/duck/assets/xgoduck_walk.onnx ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/policy; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
export QING_HOST=127.0.0.1:8099 QING_CODE=4821
api() { curl -s -m 10 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d "$1"; }
start() {
  (cd sim/vibeduck && exec uv run -q mcu.py --secs "$2" --trace "$PWD/../../$OUT/$1.jsonl") > "$OUT/$1.mcu.log" 2>&1 &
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
# 「新的」走路策略：就是同一个文件，换个地方传。坏的：截掉后一半。
cp apps/duck/assets/xgoduck_walk.onnx "$TMPDIR/new.onnx"
head -c 300000 apps/duck/assets/xgoduck_walk.onnx > "$TMPDIR/bad.onnx"

start first 40
call '{"tool":"duck.policy","args":{}}' > "$OUT/list0.json"
scripts/duck-policy.sh walk "$TMPDIR/new.onnx" > "$OUT/new.txt"
call '{"tool":"duck.walk","args":{"vx":0.15,"vy":0,"turn":0,"secs":4}}' > "$OUT/walk.json"; sleep 6
scripts/duck-policy.sh walk "$TMPDIR/bad.onnx" > "$OUT/bad.txt"
call '{"tool":"duck.policy","args":{}}' > "$OUT/list1.json"
curl -s -m 10 -H 'X-Qing-Code: 4821' --data-binary @"$TMPDIR/new.onnx" "http://127.0.0.1:8099/api/apps/file?app=duck&name=../x" > "$OUT/escape.json"
curl -s -m 10 -H 'X-Qing-Code: 4821' --data-binary @"$TMPDIR/new.onnx" "http://127.0.0.1:8099/api/apps/file?app=nobody&name=x.onnx" > "$OUT/nobody.json"
# 没口令：大的不读请求体就断开，小的回「要先配对」。都不放进数据目录。
curl -s -m 10 --data-binary @"$TMPDIR/new.onnx" "http://127.0.0.1:8099/api/apps/file?app=duck&name=x.onnx" > "$OUT/nocode.json"
head -c 1000 "$TMPDIR/new.onnx" > "$TMPDIR/small.onnx"
curl -s -m 10 --data-binary @"$TMPDIR/small.onnx" "http://127.0.0.1:8099/api/apps/file?app=duck&name=x.onnx" > "$OUT/nocode-small.json"
ls "$TMPDIR/qing-data/duck/" > "$OUT/data-files.txt" 2>&1
stop

# 重启：说过用传来的，可传来的现在是坏的。
start second 25
call '{"tool":"duck.policy","args":{}}' > "$OUT/list2.json"
scripts/duck-policy.sh walk "$TMPDIR/new.onnx" > "$OUT/again.txt"
scripts/duck-policy.sh walk 原来的 > "$OUT/back.txt"
call '{"tool":"duck.policy","args":{}}' > "$OUT/list3.json"
call '{"tool":"duck.walk","args":{"vx":0.15,"vy":0,"turn":0,"secs":4}}' > "$OUT/walk2.json"; sleep 6
stop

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
def lines(name):
    try:
        return [json.loads(l) for l in open(f"{out}/{name}.txt") if l.strip()]
    except (OSError, ValueError):
        return []
def uses(name, policy):
    for p in (j(name).get("result") or {}).get("policies", []):
        if p["name"] == policy:
            return p["use"]
first, second = open(f"{out}/first.log").read(), open(f"{out}/second.log").read()
def walked(name):
    t = [r for r in map(json.loads, open(f"{out}/{name}.jsonl")) if not r["relaxed"]]
    return max(r["x"] for r in t) - t[0]["x"], max(r["tilt"] for r in t)
check("没有策略" not in first and uses("list0", "walk") == "原来的", "开机从 assets/ 读到八个策略，都用原来的")
new = lines("new")
check(len(new) == 2 and new[0].get("ok") and new[1].get("ok"), "传上去一个新的走路策略，查过了，换上")
d, tilt = walked("first")
check(d > 0.3 and tilt < 30, f"换上以后还能走：走了 {d:.2f} 米，最歪 {tilt:.0f}°")
bad = lines("bad")
err = (bad[1].get("error") or "") if len(bad) == 2 else ""
check(len(bad) == 2 and bad[0].get("ok") and not bad[1].get("ok") and "读不懂" in err, f"传一个坏的：收下了，不换（{err[:30]}）")
check(uses("list1", "walk") == "传来的", "不换的时候，还用刚才那个好的")
check(not j("escape").get("ok") and not j("nobody").get("ok"), "文件名带 ../、没起过的 app：不收")
files = open(f"{out}/data-files.txt").read().split()
check(open(f"{out}/nocode.json").read() == "" and "要先配对" in j("nocode-small").get("error", "") and "in-x.onnx" not in files,
      "没口令：大的不读就断开，小的说要先配对，都没放进去")
check("walk：传来的读不懂" in second and "用原来的" in second and uses("list2", "walk") == "原来的",
      "重启：传来的坏了，用原来的")
again, back = lines("again"), lines("back")
check(len(again) == 2 and again[1].get("ok") and back and back[0].get("ok") and uses("list3", "walk") == "原来的",
      "再传好的、换上，再退回原来的")
d, tilt = walked("second")
check(d > 0.3 and tilt < 30, f"退回以后还能走：走了 {d:.2f} 米")
check("panicked" not in first + second, "没崩")
print(f"== {'全过' if not fail else f'{fail} 项没过'}")
sys.exit(1 if fail else 0)
PY
