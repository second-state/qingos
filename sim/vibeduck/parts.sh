#!/usr/bin/env bash
# 开机自查：MCU 连上 3 秒以后查一遍舵机、IMU、电池、两个测距。跑三次仿真：
#   都接好了：只记一行「都好」，不打扰人；
#   12 号舵机没接上、后面的测距没接（--gone 12 --no-range back）：说出这两件，叫它站，不站；
#   IMU 读不到（--no-imu，MCU 不发传感器帧）：说出来，叫它站，说读不到 IMU，不说「没连上」。
# 假模型，说的话只走意图。要先跑过 sim/vibeduck/get.sh。约一分钟。
#
#   sim/vibeduck/parts.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/parts; mkdir -p "$OUT"
run() {
  local name=$1; shift
  export TMPDIR=$(mktemp -d)
  (cd sim/vibeduck && exec uv run -q mcu.py --secs 20 "$@") > "$OUT/$name-mcu.log" 2>&1 &
  local sim=$!
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$name-mcu.log" 2>/dev/null && break; sleep 0.5; done
  timeout 30 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/parts.txt --db :memory: 2>&1 \
    | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/$name.log"
  kill -INT $sim 2>/dev/null; wait $sim 2>/dev/null
  rm -rf "$TMPDIR"
}
run good
run gone --gone 12 --no-range back
run noimu --no-imu
python3 -I - "$OUT" <<'PY'
import sys
out = sys.argv[1]
good, gone, noimu = (open(f"{out}/{n}.log").read() for n in ["good", "gone", "noimu"])
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
check("开机自查：都好" in good and "开机自查有问题" not in good, "都接好了：记一行「都好」，不说")
check("开机自查有问题。舵机：12 号没回话" in gone and "后面的测距：没数" in gone, "少了 12 号、后面的测距：说出来")
check("前面的测距：" not in gone and "IMU：" not in gone, "接好的不说")
check("12 号舵机没回话，先不动" in gone, "叫它站：不站，说少了 12 号")
check("IMU：没数：MCU 读不到 IMU" in noimu, "IMU 读不到：说出来")
check("MCU 读不到 IMU，不能动" in noimu and "身体没连上" not in noimu, "叫它站：说读不到 IMU，不说没连上")
check(all("panicked" not in l for l in [good, gone, noimu]), "没崩")
sys.exit(1 if fail else 0)
PY
