#!/usr/bin/env bash
# 运动进程的 QEMU 验收（ADR 0050）：参考机型 robot 的镜像开机，qinit 起运动进程，运行时经身体接口连它。
# 电机是开发机上的 MuJoCo 仿真（sim/robot/sim.py），QEMU 里经 10.0.2.2:7700 的 UDP 连过去。要对上：
#   qinit 起了运动进程，用它自己的用户；运行时有了身体的心跳；
#   说「站起来」走参考 app 到身体；站起来以后推一下不倒、全部停下回「停了」、趴下、再站起来；
#   说「往前走 5 秒」要问人（远端档），按 B 以后策略网络走起来（ADR 0052）；
#   说「速度上限改成 30」要按实体键才改，运动进程收到 30%；
#   串口上 /quit 关机：qinit 先让运动进程去安全姿势，趴下、放软了才关机。
#
#   QING_OUT=image/out/robot MACHINE=robot image/build.sh && image/robot-test.sh    # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
export QING_OUT=${QING_OUT:-image/out/robot}
OUT=$QING_OUT
[ -f "$OUT/vmlinuz" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先出镜像：QING_OUT=$OUT MACHINE=robot image/build.sh"; exit 1; }
grep -q qmotion <(gzip -dc "$OUT/initramfs.cpio.gz" | cpio -t 2>/dev/null) || { echo "$OUT 的镜像里没有 qmotion：要 MACHINE=robot"; exit 1; }
[ -f sim/robot/out/mujoco_menagerie/unitree_go2/scene.xml ] || sim/robot/get.sh || exit 1
LOG=$OUT/robot.log
FIFO=$OUT/robot.fifo
TRACE=$(realpath -m "$OUT")/robot-trace.jsonl   # QING_OUT 可以是相对的，也可以是绝对的
# 每次一块新的状态盘：上次按过「以后都行」，这次就不问了。
STATE=$OUT/robot-state.img
rm -f "$STATE"; truncate -s 64M "$STATE"; mkfs.ext4 -q -F -L qing-state "$STATE"
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
(cd sim/robot && exec uv run -q sim.py --port 7700 --secs 400 --trace "$TRACE" --push-standing 2,0,60) > "$OUT/robot-sim.log" 2>&1 & SIM=$!
for _ in $(seq 120); do grep -q "等运动进程" "$OUT/robot-sim.log" 2>/dev/null && break; sleep 0.25; done
( QING_STATE=$STATE image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $SIM 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null; }
wait_for() {  # 等第 $2 次「$1」，最多 $3 秒
  for _ in $(seq "$3"); do
    [ "$(clean | grep -c -- "$1")" -ge "$2" ] && return 0
    sleep 1
  done
  return 1
}
fail=
step() { if "$@"; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
step wait_for "starting /bin/qmotion" 1 120
step wait_for "\[motion\] user 1020" 1 30
step wait_for "body\].*heartbeat received" 1 120
sleep 2
printf '站起来\n' >&3          # 参考 app go2 的本地档能力：直接做（ADR 0051）
step wait_for "task 1 done" 1 30
step wait_for "好，站起来" 1 5
sleep 5   # 站起来 2 秒后仿真推一下
printf '/halt\n' >&3
step wait_for "the other side stopped" 1 10
sleep 1
printf '/resume\n' >&3; sleep 1
printf '/body 趴下\n' >&3
step wait_for "task 2 done" 1 30
printf '/body 站起来\n' >&3
step wait_for "task 3 done" 1 30
printf '往前走 5 秒\n' >&3       # 远端档：第一次问人（ADR 0052 的走路，0051 的表）
step wait_for "要往前走，允许吗" 1 20
printf '/b\n' >&3
step wait_for "task 4 done" 1 30
printf '速度上限改成 30\n' >&3   # 不可逆档：每次问人（串口的 /a 是确认键）
step wait_for "把身体的速度上限改成 30%" 1 20
printf '/a\n' >&3
step wait_for "speed limit: 30%" 1 20
printf '/body\n' >&3; sleep 2
printf '/quit\n' >&3
step wait_for "telling the motion process to go to the safe pose" 1 30
gone=
for _ in $(seq 60); do kill -0 $Q 2>/dev/null || { gone=1; break; }; sleep 1; done
if [ -n "$gone" ]; then echo "  ok   关机了"; else echo "  FAIL 60 秒还没关机"; fail=1; fi
sleep 1; kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$TRACE" "$LOG" <<'PY' || fail=1
import json, re, sys
rows = [json.loads(l) for l in open(sys.argv[1])]
log = re.sub(r"\x1b\[[0-9;]*m", "", open(sys.argv[2], errors="replace").read())
bad = 0
def check(ok, what):
    global bad
    print(("  ok   " if ok else "  FAIL ") + what)
    bad += not ok
check(any(r["z"] > 0.25 for r in rows), f"站起来了：躯干最高 {max(r['z'] for r in rows):.3f} 米")
pushed = [i for i, r in enumerate(rows) if r.get("push")]
after = rows[pushed[0]:pushed[0] + 75] if pushed else []
check(bool(after) and all(r["z"] > 0.22 for r in after), f"推一下没倒：最多歪 {max((r['tilt'] for r in after), default=0):.1f}°")
check("exiting: going to the safe pose" in log, "运动进程收到关机，先去安全姿势")
end = rows[-25:]
check(all(r["z"] < 0.15 and not r["strong"] for r in end), f"关机以后趴着、放软了：躯干 {end[-1]['z']:.3f} 米")
walked = [r["x"] for r in rows]
check(max(walked) - min(walked) > 0.5, f"往前走了：走出去 {max(walked) - min(walked):.2f} 米")
check(max(r["tilt"] for r in rows) < 45, f"一次都没摔：最多歪 {max(r['tilt'] for r in rows):.1f}°")
h = re.findall(r'health (\{.*?\})', log)
if h:
    s = json.loads(h[-1])
    print(f"  QEMU 里（没有 KVM 时是模拟的 CPU，只看个数）：每拍最晚醒 {s['worst_late_us']} 微秒，平均 {s['mean_late_us']}，超时 {s['overruns']} 次")
sys.exit(1 if bad else 0)
PY
clean | grep -aE "\[init\].*(qmotion|motion process)|\[motion\]" | head -12
if [ -z "$fail" ]; then echo "== 运动进程在 QEMU 里过了"; else echo "== 有一步没过，看 $LOG"; exit 1; fi
