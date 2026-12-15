#!/usr/bin/env bash
# 运动进程对着四足的仿真跑一遍（ADR 0050）：仿真当电机，运动进程照 go2.toml 控制，运行时按 e2e.txt 发命令。
# 假模型，不上网。要先跑过 sim/robot/get.sh（它取模型）。约一分钟。
#
#   sim/robot/e2e.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -f sim/robot/out/mujoco_menagerie/unitree_go2/scene.xml ] || sim/robot/get.sh || exit 1
cargo build -q -p qdevice && cargo build -q --release -p qmotion || exit 1
# 参考 app：只交 .wasm，运行时装的时候编本机码（ADR 0047）。
(cd sim/robot/app && cargo build -q --release --target wasm32-unknown-unknown) || exit 1
rm -f sim/robot/app/bin/go2.cwasm  # 旧的本机码不会跟着 .wasm 重编
mkdir -p sim/robot/app/bin && cp sim/robot/app/target/wasm32-unknown-unknown/release/go2.wasm sim/robot/app/bin/go2.wasm
OUT=sim/robot/out/e2e; rm -rf "$OUT"; mkdir -p "$OUT"
T=$(mktemp -d); SOCK="$T/body.sock"; PORT=$((7700 + RANDOM % 200))
(cd sim/robot && exec uv run -q sim.py --port $PORT --secs 62 --trace "$PWD/out/e2e/trace.jsonl" --push 7.5,0,60) > "$OUT/sim.log" 2>&1 &
SIM=$!
trap 'kill $SIM $MOT 2>/dev/null; rm -rf "$T"' EXIT
for _ in $(seq 120); do grep -q "等运动进程" "$OUT/sim.log" 2>/dev/null && break; sleep 0.25; done
QMOTION_HEALTH=1 target/release/qmotion --robot sim/robot/go2.toml --motors sim:127.0.0.1:$PORT --listen "unix:$SOCK" > "$OUT/qmotion.log" 2>&1 &
MOT=$!
sed "s|BODY_SOCK|$SOCK|" sim/robot/qing.toml > "$T/qing.toml"
sleep 0.5
timeout 75 target/debug/qing --config "$T/qing.toml" --app sim/robot/app --script sim/robot/e2e.txt --db :memory: 2>&1 \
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
check("heartbeat received" in qing and "the other side is Go2 仿真" in qing, "运行时和运动进程连上了")
check('refused: unknown task "跳"' in qing, "不认的名字回「不做」")
stood = [r for r in rows if r["z"] > 0.25]
check(bool(stood), f"站起来了：躯干最高 {max(r['z'] for r in rows):.3f} 米")
push = at(7.5, 9.5)
check(push and all(r["z"] > 0.22 for r in push) and max(r["tilt"] for r in push) < 30,
      f"推一下没倒：最多歪 {max((r['tilt'] for r in push), default=0):.1f}°")
check("the other side stopped" in qing, "全部停下：运动进程回了「停了」")
check("not sent: everything is stopped" in qing, "停着时运行时不发「做什么」")
lie = [r for r in rows if r["strong"] and r["z"] < 0.15 and r["t"] > 10]
check(bool(lie), "继续以后趴下了")
check(len(re.findall(r"task \d+ done", qing)) >= 3, "站起来、趴下、站起来都报了做完")
check('going to the safe pose "趴下"' in mot, "运行时退出后，运动进程去安全姿势")
check("好，站起来" in qing and "好，趴下" in qing, "说「站起来」「趴下」：app 经身体接口发了「做什么」")
check("speed limit: 50%" in mot, "开机时运动进程收到系统的速度上限 50%")
check("把身体的速度上限改成 20%" in qing and "speed limit: 20%" not in mot, "改速度上限要问人：按取消就不改")
check("speed limit: 30%" in mot and "从 50% 改成了 30%" in qing, "按了实体键才改成 30%")
walk = [r for r in rows if r["t"] > 28]
x0 = walk[0]["x"] if walk else 0
check(walk and max(r["x"] for r in walk) - x0 > 0.8, f"往前走了：走出去 {max((r['x'] for r in walk), default=0) - x0:.2f} 米（命令 0.8 米每秒 × 30%，5 秒）")
check(qing.count("要往前走，允许吗") == 1 and qing.count("[guard] go2.forward") == 2, "往前走是远端档：第一次问人，按了 B 以后不再问")
yaws = [r["yaw"] for r in walk]
turned = sum(abs((b - a + 180) % 360 - 180) for a, b in zip(yaws, yaws[1:]))
check(turned > 30, f"转圈了：一共转了 {turned:.0f}°")
check(qing.count("the other side stopped") >= 2, "走着的时候全部停下：运动进程回了「停了」")
check("stand up first" not in mot and "walking policy:" in mot, "运动进程接上了走路的策略")
end = rows[-25:]
check(all(r["z"] < 0.15 and not r["strong"] for r in end), f"最后趴着、放软了：躯干 {end[-1]['z']:.3f} 米")
check(max(r["tilt"] for r in rows) < 45, f"一次都没摔：最多歪 {max(r['tilt'] for r in rows):.1f}°")
h = re.findall(r'health (\{.*\})', mot)
if h:
    s = json.loads(h[-1])
    print(f"  开发机上：每拍最晚醒 {s['worst_late_us']} 微秒，平均 {s['mean_late_us']}，算一拍最久 {s['worst_work_us']} 微秒，超时 {s['overruns']} 次（不是实时内核，只看个数）")
print("\n全过" if not fail else f"\n{fail} 项没过，日志在 {out}/")
sys.exit(1 if fail else 0)
PY
