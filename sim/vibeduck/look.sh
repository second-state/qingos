#!/usr/bin/env bash
# 看看（ADR 0025）：对着小黄鸭的仿真说「看看前面有什么」。第一次问授权，按「以后都行」；拍一张、送去看、说一句「拍了一张，送去看了」。
# 第二次不再问。只说「看看前面」还是鸭子转头，不拍。
# 假模型、假摄像头（QING_CAMERA_FILE），不联网。要先跑过 sim/vibeduck/get.sh。约二十秒。
#
#   sim/vibeduck/look.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/look; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
export QING_CAMERA_FILE="$PWD/apps/family/assets/sample-couple.jpg"
(cd sim/vibeduck && exec uv run -q mcu.py --secs 20) > "$OUT/mcu.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null; rm -rf "$TMPDIR"' EXIT
for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/mcu.log" 2>/dev/null && break; sleep 0.5; done
timeout 30 target/debug/qing --config sim/vibeduck/qing.toml --app apps/duck --script sim/vibeduck/look.txt --db :memory: 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$OUT/qing.log"
kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
python3 -I - "$OUT" <<'PY'
import sys
log = open(f"{sys.argv[1]}/qing.log").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
check(log.count("要用摄像头拍一张，送去看图，回答看到了什么，允许吗") == 1, "第一次问授权，第二次不问")
check("qing.look · 拍了一张送去看了（前面有什么）" in log, "看看前面有什么：拍了一张，送去看")
check("qing.look · 拍了一张送去看了（地上有没有球）" in log, "看看地上有没有球：拍了一张，送去看")
check(log.count("拍了一张，送去看了。假模型看了一张") == 2, "每次都说一句「拍了一张，送去看了」，再说看到的")
check(log.count("qing.look ·") == 2 and "duck.look ·" in log, "只说「看看前面」：鸭子转头，不拍")
check("panicked" not in log, "没崩")
sys.exit(1 if fail else 0)
PY
