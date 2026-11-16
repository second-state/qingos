#!/usr/bin/env bash
# 运动进程对着四足的仿真跑一遍（ADR 0050）：仿真当电机，运动进程照 go2.toml 控制，运行时按 e2e.txt 发命令。
# 假模型，不上网。要先跑过 sim/robot/get.sh（它取模型）。约半分钟。
#
#   sim/robot/e2e.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -f sim/robot/out/mujoco_menagerie/unitree_go2/scene.xml ] || sim/robot/get.sh || exit 1
cargo build -q -p qmotion -p qdevice || exit 1
OUT=sim/robot/out/e2e; rm -rf "$OUT"; mkdir -p "$OUT"
T=$(mktemp -d); SOCK="$T/body.sock"; PORT=$((7700 + RANDOM % 200))
(cd sim/robot && exec uv run -q sim.py --port $PORT --secs 26 --trace "$PWD/out/e2e/trace.jsonl" --push 7.5,0,60) > "$OUT/sim.log" 2>&1 &
SIM=$!
trap 'kill $SIM $MOT 2>/dev/null; rm -rf "$T"' EXIT
for _ in $(seq 120); do grep -q "等运动进程" "$OUT/sim.log" 2>/dev/null && break; sleep 0.25; done
QMOTION_HEALTH=1 target/debug/qmotion --robot sim/robot/go2.toml --motors sim:127.0.0.1:$PORT --listen "unix:$SOCK" > "$OUT/qmotion.log" 2>&1 &
MOT=$!
sed "s|BODY_SOCK|$SOCK|" sim/robot/qing.toml > "$T/qing.toml"
sleep 0.5
timeout 40 target/debug/qing --config "$T/qing.toml" --script sim/robot/e2e.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
sleep 3.5   # 运行时退出了：运动进程 0.5 秒后去趴下，到了放软
kill -TERM $MOT 2>/dev/null; wait $MOT 2>/dev/null
wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import json, re, sys
out = sys.argv[1]
rows = [json.loads(l) for l in open(f"{out}/trace.jsonl")]
qing = open(f"{out}/qing.log").read()
mot = open(f"{out}/qmotion.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def at(t0, t1):
    return [r for r in rows if t0 <= r["t"] < t1]

check(all(r["z"] < 0.15 for r in at(0, 1)), "开始时趴着")
check("有心跳了" in qing and "对面是 Go2 仿真" in qing, "运行时和运动进程连上了")
check("不做：不认「跳」" in qing, "不认的名字回「不做」")
stood = [r for r in rows if r["z"] > 0.25]
check(bool(stood), f"站起来了：躯干最高 {max(r['z'] for r in rows):.3f} 米")
push = at(7.5, 9.5)
check(push and all(r["z"] > 0.22 for r in push) and max(r["tilt"] for r in push) < 30,
      f"推一下没倒：最多歪 {max((r['tilt'] for r in push), default=0):.1f}°")
check("对面停了" in qing, "全部停下：运动进程回了「停了」")
check("没发：全部停下了" in qing, "停着时运行时不发「做什么」")
lie = [r for r in rows if r["strong"] and r["z"] < 0.15 and r["t"] > 10]
check(bool(lie), "继续以后趴下了")
check(qing.count("做完了") >= 3, "站起来、趴下、站起来都报了做完")
check("去安全姿势「趴下」" in mot, "运行时退出后，运动进程去安全姿势")
end = rows[-25:]
check(all(r["z"] < 0.15 and not r["strong"] for r in end), f"最后趴着、放软了：躯干 {end[-1]['z']:.3f} 米")
check(max(r["tilt"] for r in rows) < 45, f"一次都没摔：最多歪 {max(r['tilt'] for r in rows):.1f}°")
h = re.findall(r'健康 (\{.*\})', mot)
if h:
    s = json.loads(h[-1])
    print(f"  开发机上：每拍最晚醒 {s['worst_late_us']} 微秒，平均 {s['mean_late_us']}，算一拍最久 {s['worst_work_us']} 微秒，超时 {s['overruns']} 次（不是实时内核，只看个数）")
print("\n全过" if not fail else f"\n{fail} 项没过，日志在 {out}/")
sys.exit(1 if fail else 0)
PY
