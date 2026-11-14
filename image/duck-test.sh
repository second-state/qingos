#!/usr/bin/env bash
# 小黄鸭的镜像在 QEMU 里对着仿真跑（ADR 0021 第 2 步的系统部分）：定频调 app、帧走真的串口（virtio 串口），
# MCU 是宿主机上的仿真：vibeduck 仓库的 sim/mcu.py（VIBEDUCK 指那个仓库，默认平级的 ../vibeduck）。要对上：
#   鸭子的镜像没屏也开得了机；没有那三根 GPIO，刷固件报没成、接着跑；
#   app 每秒发 50 个目标；「往前走」走出去，「坐下」坐下了，「全部停下」后半路停住；
#   运行时 /quit 以后 MCU 0.5 秒放松。
#
#   MACHINE=vibeduck ARCH=arm64 image/docker/build.sh   # 先出鸭子的镜像（要先跑 vibeduck 的 firmware/build.sh、sim/get.sh）
#   image/duck-test.sh                                  # 约两分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
SIMDIR=$(cd "${VIBEDUCK:-../vibeduck}/sim" 2>/dev/null && pwd) || { echo "找不到 vibeduck 仓库：放在平级的 ../vibeduck，或者设 VIBEDUCK=<目录>"; exit 1; }
grep -q '^mcu *= *"' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是鸭子的镜像：先 MACHINE=vibeduck ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/duck.log
SIMLOG=$OUT/duck-mcu.log
TRACE=$OUT/duck-trace.jsonl
FIFO=$OUT/duck.fifo
STATE=$OUT/duck-state.img
rm -f "$STATE"; truncate -s 64M "$STATE"; mkfs.ext4 -q -F -L qing-state "$STATE"
rm -f "$FIFO" "$OUT/mcu.sock" "$OUT/qmp.sock" "$OUT/monitor.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_MCU_FRAMES=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
for _ in $(seq 30); do [ -S "$OUT/mcu.sock" ] && break; sleep 0.5; done
# unix socket 的路径最长一百来个字节：用相对路径。
SOCK=$(python3 -c 'import os, sys; print(os.path.relpath(sys.argv[1], sys.argv[2]))' "$PWD/$OUT/mcu.sock" "$SIMDIR")
(cd "$SIMDIR" && exec uv run -q mcu.py --unix "$SOCK" --secs 150 --trace "$OLDPWD/$TRACE") > "$SIMLOG" 2>&1 & SIM=$!
trap 'kill $Q $SIM 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { if "$@"; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
check wait_for "它在等你说话" 120
check wait_for "刷固件没成" 1
say() { printf '%s\n' "$1" >&3; sleep "$2"; }
say "往前走" 6
say "坐下" 5
say "站起来" 4
say "往前走 10 秒" 3
say "/halt" 4
say "/quit" 3
kill $Q 2>/dev/null; wait $Q 2>/dev/null
sleep 1.5
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$TRACE" "$SIMLOG" <<'PY'
import json, math, re, sys
rows = [json.loads(l) for l in open(sys.argv[1])]
log = open(sys.argv[2]).read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
rates = [int(r) for r in re.findall(r"目标 (\d+)/秒", log)]
busy = [r for r in rates if r > 0]
check(busy and sorted(busy)[len(busy) // 2] >= 45, f"app 定频发目标：中位数 {sorted(busy)[len(busy) // 2] if busy else 0}/秒（要 50）")
on = [r for r in rows if r["targets"] > 0 and not r["relaxed"]]
check(on and max(math.hypot(r["x"], r["y"]) for r in on) > 0.2, "往前走：走出去 0.2 米以上")
check(on and min(r["z"] for r in on) < 0.10, f"坐下：躯干最低 {min(r['z'] for r in on) if on else 0:.3f} 米")
last = on[-1]["t"] if on else 0
tail = [r for r in on if r["t"] > last - 2.5]
check(tail and math.hypot(tail[-1]["x"] - tail[0]["x"], tail[-1]["y"] - tail[0]["y"]) < 0.05, "全部停下：半路停住了")
check(rows and rows[-1]["relaxed"], "运行时退出之后，MCU 让舵机放松")
sys.exit(1 if fail else 0)
PY
[ $? -eq 0 ] || fail=1
if [ -z "$fail" ]; then echo "== 鸭子的镜像在 QEMU 里对着仿真走通了"; else echo "== 有一项没过，看 $LOG 和 $SIMLOG"; exit 1; fi
