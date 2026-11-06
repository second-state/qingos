#!/usr/bin/env bash
# 叫声和唱歌（apps/duck/src/sound.rs、sing.rs，ADR 0027）对着仿真走一遍。仿真里没有喇叭：看日志和嘴的目标。
# 连上先打招呼；叫一声；换个声音；换成哔哔声（种子不变）；唱《两只老虎》的第 2 声部，给一个两秒后的 at：应该再晚两小节（4 秒）进，边唱边张嘴。
# 再不给 at 唱《小星星》（马上唱），说「别唱了」停掉；唱《生日快乐》时全部停下，也不唱了。
# 调用从控制台的 /api/call 进（和手机端一样）。假模型。要先跑过 sim/vibeduck/get.sh。约一分钟。
#
#   sim/vibeduck/sing.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/sing; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 55 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 50000\n' > "$TMPDIR/say.txt"
target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/say.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 10 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
call() { curl -s -m 30 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/call -d "$1"; }
for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
sleep 2
call '{"tool":"duck.quack","args":{}}' > "$OUT/quack.json"; sleep 1
call '{"tool":"duck.voice","args":{}}' > "$OUT/voice.json"; sleep 1
call '{"tool":"duck.voice","args":{"style":"哔哔"}}' > "$OUT/beep.json"; sleep 1
call '{"tool":"duck.voice","args":{"style":"猫叫"}}' > "$OUT/meow.json"
call '{"tool":"duck.sing","args":{"song":"不会的歌"}}' > "$OUT/bad.json"
AT=$(( $(date +%s) + 2 ))
call "{\"tool\":\"duck.sing\",\"args\":{\"song\":\"两只老虎\",\"part\":2,\"at\":$AT}}" > "$OUT/sing.json"
# 等日志里出现「唱」，记下那时的钟（毫秒）。
for _ in $(seq 150); do grep -q "唱：《两只老虎》" "$OUT/qing.log" && break; sleep 0.05; done
python3 -c 'import time; print(int(time.time() * 1000))' > "$OUT/sang_ms"
echo "$AT" > "$OUT/at"
sleep 18
call '{"tool":"duck.sing","args":{"song":"小星星"}}' > "$OUT/now.json"; sleep 2
call '{"tool":"duck.hush","args":{}}' > "$OUT/hush.json"; sleep 1
call '{"tool":"duck.hush","args":{}}' > "$OUT/hush2.json"
call '{"tool":"duck.sing","args":{"song":"生日快乐"}}' > "$OUT/bday.json"; sleep 2
api halt '{}' > /dev/null; sleep 1
api resume '{}' > /dev/null; sleep 1
call '{"tool":"duck.hush","args":{}}' > "$OUT/hush3.json"; sleep 1
kill $QING 2>/dev/null; wait $QING 2>/dev/null
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, sys
out = sys.argv[1]
log = open(f"{out}/qing.log").read()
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
check(log.count("叫：打招呼") >= 1, "连上了：打招呼")
check(j("quack").get("ok") and "叫：叫一声" in log, "叫一声：叫了")
voice = j("voice")
check(voice.get("ok") and log.count("叫：打招呼") >= 2, f"换个声音：换了，再打个招呼（{(voice.get('result') or {}).get('pitch_hz')} 赫兹）")
beep = (j("beep").get("result") or {})
check(j("beep").get("ok") and beep.get("style") == "哔哔" and beep.get("voice") == (voice.get("result") or {}).get("voice")
      and log.count("叫：打招呼") >= 3, f"换成哔哔声：还是这只鸭子，再打个招呼（{beep.get('pitch_hz')} 赫兹），接着用哔哔声唱")
check(not j("meow").get("ok") and "鸭子叫、哔哔" in json.dumps(j("meow"), ensure_ascii=False), "没有的声音：说有哪几种")
check(not j("bad").get("ok") and "会两只老虎" in json.dumps(j("bad"), ensure_ascii=False), "不会的歌：说会哪几首")
check(j("sing").get("ok") and "唱：《两只老虎》" in log, "唱了《两只老虎》")
late = int(open(f"{out}/sang_ms").read()) / 1000 - int(open(f"{out}/at").read())
check(3.9 < late < 4.35, f"第 2 声部：到点以后晚两小节（4 秒）进，量的有 0.1 到 0.2 秒是脚本自己的（{late:.2f} 秒）")
trace = [t for t in map(json.loads, open(f"{out}/trace.jsonl")) if not t["relaxed"]]
opened = [t for t in trace if t["mouth"] > 0]
check(opened, "唱的时候张嘴")
if opened:
    span = [t for t in trace if opened[0]["t"] <= t["t"] <= opened[0]["t"] + 15.5]
    share = sum(t["mouth"] > 0 for t in span) / len(span)
    check(0.6 < share < 0.95, f"一个音张一次，音和音之间合上（{share:.0%} 的时间张着）")
    check(all(t["mouth"] == 0 for t in trace if t["t"] < opened[0]["t"] - 0.1), "没唱的时候不张嘴")
check("《两只老虎》唱完了" in log, "唱完了")
check(j("now").get("ok") and "唱：《小星星》" in log, "不给 at：马上唱")
check(j("hush").get("ok") and "不唱了：停掉在放的" in log and "duck 停了它放的声音" in log, "说别唱了：系统停掉在放的")
check(not j("hush2").get("ok") and "没在唱" in json.dumps(j("hush2"), ensure_ascii=False), "再说：没在唱")
check("唱：《生日快乐》" in log and not j("hush3").get("ok"), "唱的时候全部停下：也不唱了")
check(trace[-1]["mouth"] == 0, "嘴合上了")
check(all(t["tilt"] < 30 for t in trace), "一直站着")
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
