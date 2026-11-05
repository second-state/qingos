#!/usr/bin/env bash
# 摇杆对着仿真走一遍（ADR 0021「人直接控制」）：像手机端一样从控制台的 /api/stick 推，看身体和日志。
# 要先跑过 sim/vibeduck/get.sh。约半分钟。
#
#   sim/vibeduck/stick.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/stick; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
(cd sim/vibeduck && exec uv run -q mcu.py --secs 34 --trace "$PWD/../../$OUT/trace.jsonl") > "$OUT/mcu.log" 2>&1 &
SIM=$!
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
printf 'sleep 32000\n' > "$TMPDIR/idle.txt"
target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/idle.txt" --db :memory: > "$OUT/qing.log" 2>&1 &
QING=$!
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
api() { curl -s -m 1 -H 'X-Qing-Code: 4821' "http://127.0.0.1:8099/api/$1" ${2:+-d "$2"}; }
for _ in $(seq 40); do api state >/dev/null && break; sleep 0.25; done
push() { # 四个数 推几秒；松不松
  for _ in $(seq $(( $5 * 10 ))); do api stick "{\"app\":\"duck\",\"axes\":[$1,$2,$3,$4]}" >/dev/null; sleep 0.1; done
}
api apps > "$OUT/apps.json"
sleep 2
api "watch?app=duck" > "$OUT/watch-idle.json"
(sleep 1.5; api "watch?app=duck" > "$OUT/watch.json") &                     # 推着时看一眼现况
(sleep 1; api say '{"text":"坐下"}' > "$OUT/say.json") &                     # 推着时叫它坐下：人说了算，不坐
push 0 1 0 0 3; api stick '{"app":"duck","axes":[0,0,0,0]}' >/dev/null   # 往前推 3 秒，松开
sleep 3
(sleep 1; api halt '{}' >/dev/null) & push 0 1 0 0 3                           # 推着推着全部停下：停住，一直推也不动
api stick '{"app":"duck","axes":[0,0,0,0]}' >/dev/null; push 0 1 0 0 1         # 松手再推：又能开（不用按继续）
api stick '{"app":"duck","axes":[0,0,0,0]}' >/dev/null
sleep 2
api stick '{"app":"duck","axes":[0,1,0,0]}' >/dev/null                   # 推一下就断了：0.5 秒后自己停
sleep 4
api stick '{"app":"nobody","axes":[0,1,0,0]}' > "$OUT/nobody.json"
kill $QING 2>/dev/null; wait $QING 2>/dev/null
sleep 1; kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, math, sys
out = sys.argv[1]
# 只看舵机用着力的时候：运行时退出以后舵机放松、趴下，那不是走。
rows = [r for r in map(json.loads, open(f"{out}/trace.jsonl")) if r["targets"] > 0 and not r["relaxed"]]
log = open(f"{out}/qing.log").read()
drives = [l.split("] ", 1)[1].strip() for l in log.splitlines() if "人用摇杆开了" in l]
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
# 每 0.5 秒看一次走了多远，连着走的算一段。
step = [(a["t"], math.hypot(b["x"] - a["x"], b["y"] - a["y"])) for a, b in zip(rows[::5], rows[5::5])]
segs, cur = [], None
for t, d in step:
    if d > 0.02:
        cur = [cur[0] if cur else t, t + 0.5, (cur[2] if cur else 0) + d]
    elif cur:
        segs.append(cur); cur = None
if cur: segs.append(cur)
print("   走的几段（开始、结束、米）：", [[round(x, 2) for x in s] for s in segs])
check(len(segs) > 0 and segs[0][1] - segs[0][0] >= 2.5 and segs[0][2] > 0.15, "往前推 3 秒：走出去 0.15 米以上")
check(len(segs) == 4 and segs[1][1] - segs[1][0] <= 1.5, "推着时全部停下：停住了，一直推也不动")
check(len(segs) == 4 and segs[2][2] > 0.03, "停下以后松手再推：又走了")
check(len(segs) < 2 or segs[-1][1] - segs[-1][0] <= 1.5, "推一下就断了：1.5 秒内停住")
check("摔了" not in log, "一次都没摔")
# 推着的第 1 秒说「坐下」：上面第一项已经看了这段走满了 2.5 秒，这里看它回的话。
check("没成：人正在用摇杆开" in log, "推着时叫它坐下：不坐，回一句人正在开")
# 3 秒是推的时间；curl 一次几十毫秒，开出来的秒数会多一点。
said = drives
check(len(said) == 4 and said[3] == "人用摇杆开了 duck（0 秒）" and said[0] in ("人用摇杆开了 duck（3 秒）", "人用摇杆开了 duck（4 秒）"),
      f"日志四行，停下以后没松手推的不算：{said}")
check("[guard]" not in log, "摇杆不过守门人：日志里没有守门人放行的行")
check("没有在跑的 app" in open(f"{out}/nobody.json").read(), "没在跑的 app：控制台不收")
apps = json.load(open(f"{out}/apps.json"))
check(any(a["name"] == "duck" and a["stick"] and a["running"] for a in apps), "app 清单里有能用摇杆开的 duck（手机端靠它找）")
# 现况（scripts/duck-watch.py 读的那份）：要了什么、在做什么、每个关节，回路和传感器各多少次一秒。
try:
    idle, w = json.load(open(f"{out}/watch-idle.json"))["watch"], json.load(open(f"{out}/watch.json"))["watch"]
except (OSError, ValueError, KeyError):
    idle = w = None
check(w is not None, "控制台交得出现况")
if w:
    check(len(w["joints"]) == 15 and all(j["now"] is not None for j in w["joints"]), "现况里 15 个关节都有实际的角度")
    check(45 <= w["hz"]["loop"] <= 55 and w["hz"]["sensor"] >= 100, f"回路 {w['hz']['loop']} Hz、传感器 {w['hz']['sensor']} Hz")
    check(w["asked"] and w["asked"]["what"].startswith("摇杆") and w["asked"]["refused"] is None, f"要它做的是摇杆：{w['asked']}")
    check(w["doing"]["who"] == "walk" and w["doing"]["twist"][0] > 0 and w["doing"]["servos"], f"推着时实际在走：{w['doing']}")
    check(idle["why"] is None and idle["asked"] is None, f"没推的时候没有要求、没有不一样的理由：{idle['why']}")
sys.exit(1 if fail else 0)
PY
