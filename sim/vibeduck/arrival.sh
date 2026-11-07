#!/usr/bin/env bash
# 到货验收脚本（scripts/duck-arrival.py）对着仿真走三段。组播只走本机、换了端口。
# 一、只走不用人动手的那几项（--auto）。仿真里没对时（没联网），「对时」该没过；别的该都过。
# 二、要人动手、脚本来判的两项（推倒、爬不起来），从第 12 项走：回车由管道给，推、卡住、松开由仿真按时做。
# 三、IMU 校准（第 6 项）：先站起来，仿真按住身体不动，这就是人扶正了。
# 假模型。要先跑过 sim/vibeduck/get.sh。约五分钟。
#
#   sim/vibeduck/arrival.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
[ -d image/out/vibeduck/xgoduck_rl ] || { echo "先跑 sim/vibeduck/get.sh"; exit 1; }
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh apps/duck || exit 1
OUT=image/out/vibeduck/arrival; rm -rf "$OUT"; mkdir -p "$OUT"
export TMPDIR=$(mktemp -d)
export QING_LAN_PORT=$(( 20000 + $$ % 20000 )) QING_LAN_IF=127.0.0.1
trap 'kill $SIM $QING 2>/dev/null; rm -rf "$TMPDIR"' EXIT
# 开一段：名字、仿真跑几秒、仿真多给的参数。
start() {
  (cd sim/vibeduck && exec uv run -q mcu.py --secs "$2" "${@:3}") > "$OUT/$1.mcu.log" 2>&1 &
  SIM=$!
  for _ in $(seq 60); do grep -q "等运行时连上来" "$OUT/$1.mcu.log" 2>/dev/null && break; sleep 0.5; done
  printf "sleep $(( $2 * 1000 - 5000 ))\n" > "$TMPDIR/say.txt"
  target/debug/qing --config sim/vibeduck/stick.toml --app apps/duck --script "$TMPDIR/say.txt" --db :memory: > "$OUT/$1.log" 2>&1 &
  QING=$!
  for _ in $(seq 40); do curl -s -m 1 -H 'X-Qing-Code: 4821' http://127.0.0.1:8099/api/state >/dev/null && break; sleep 0.25; done
}
stop() {
  kill $QING 2>/dev/null; wait $QING 2>/dev/null
  kill -INT $SIM 2>/dev/null; wait $SIM 2>/dev/null
}
start auto 100
sleep 3
QING_HOST=127.0.0.1:8099 QING_CODE=4821 python3 -I scripts/duck-arrival.py --auto > "$OUT/arrival.txt" 2>&1
echo "退出码 $?" >> "$OUT/arrival.txt"
stop
# 第二段：第 20 秒往旁边推倒（第 12 项）；30 秒往前推倒、31.5 秒卡住（第 13 项），约 65 秒放弃，
# 脚本等 20 秒没人碰；92 秒松开、93 秒拨一下，该站起来。
start hand 125 --push 20,0,12 --push 30,12,0 --pin 31.5,92 --push 93,0,15
sleep 7
printf '\n\n\n\n' | QING_HOST=127.0.0.1:8099 QING_CODE=4821 python3 -I scripts/duck-arrival.py --from 12 > "$OUT/hand.txt" 2>&1
echo "退出码 $?" >> "$OUT/hand.txt"
stop
# 第三段：先站起来，第 12 秒起仿真按住身体。脚本放松它、校准，到第 7 项等回车时停（管道只给一个回车）。
start imu 45 --pin 12,45
curl -s -H 'X-Qing-Code: 4821' -d '{"tool":"duck.stand"}' http://127.0.0.1:8099/api/call >/dev/null
sleep 14
printf '\n' | QING_HOST=127.0.0.1:8099 QING_CODE=4821 python3 -I scripts/duck-arrival.py --from 6 > "$OUT/imu.txt" 2>&1
stop
python3 -I - "$OUT" <<'PY'
import sys
out = sys.argv[1]
text = open(f"{out}/arrival.txt").read()
hand = open(f"{out}/hand.txt").read()
imu = open(f"{out}/imu.txt").read()
fail = 0
def check(ok, what):
    global fail
    print(("  ok   " if ok else "  FAIL ") + what)
    fail += not ok
def got(name, text=text):
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if line.strip().endswith(name) and i + 1 < len(lines):
            # 要人动手的，说做什么和结果在同一行：取「过：」「没过：」起的那段。
            nxt = lines[i + 1]
            for m in ("没过：", "过：", "记下：", "跳过："):
                if m in nxt:
                    return nxt[nxt.index(m):].strip()
    return ""
for name in ["连上", "舵机都在", "电池和温度", "陀螺仪的零偏", "站起来", "测距", "组播", "停下"]:
    r = got(name)
    check(r.startswith("过："), f"{name}：{r}")
check(got("对时").startswith("没过："), f"对时没过（仿真没联网）：{got('对时')}")
check(not any(n in text for n in ["IMU 校准", "关节方向", "叫一声", "推倒"]), "要人动手的没走")
check("退出码 1" in text, "有没过的，退出码是 1")
check("结果在 " in text, "写了结果文件")
for name in ["推倒、爬起来", "爬不起来时放软、喊人"]:
    r = got(name, hand)
    check(r.startswith("过："), f"{name}：{r}")
check("退出码 0" in hand, "第二段都过，退出码是 0")
r = got("IMU 校准", imu)
check(r.startswith("过："), f"IMU 校准：{r}")
sys.exit(1 if fail else 0)
PY
