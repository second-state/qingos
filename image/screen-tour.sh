#!/usr/bin/env bash
# 小屏巡礼：在 QEMU 里开机，走一遍家、卡流、问话卡、设置四页，每页截一张图。
# 图在 image/out/shots/。串口记录在 image/out/tour.log。
#
#   image/screen-tour.sh
#
# 要 image/build.sh 出过镜像。没有 KVM 也能跑（TCG 慢，开机约半分钟到一分钟）。
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=image/out
SHOTS=$OUT/shots
rm -rf "$SHOTS"; mkdir -p "$SHOTS"
LOG=$OUT/tour.log
FIFO=$OUT/tour.fifo
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"

# 开机。stdin 是 fifo，我们往里写就是在串口上打字。
( image/run.sh < "$FIFO" > "$LOG" 2>&1 ) &
QEMU=$!
exec 3> "$FIFO"
cleanup() { printf '/quit\n' >&3 2>/dev/null || true; sleep 2; kill $QEMU 2>/dev/null || true; exec 3>&- || true; rm -f "$FIFO"; }
trap cleanup EXIT

say() { printf '%s\n' "$1" >&3; }
tap() { python3 image/touch.py "$1" "$2" >/dev/null; }
shot() { sleep "${2:-1.5}"; python3 image/shot.py "$SHOTS/$1.png"; }

echo "== 等开机（看串口上出现小屏那一行）；开机画面能截到就截"
for i in $(seq 480); do
  grep -q '小屏' "$LOG" 2>/dev/null && break
  if [ -S "$OUT/monitor.sock" ] && grep -q 'qing-init' "$LOG" 2>/dev/null && [ ! -f "$SHOTS/00-boot.png" ]; then
    python3 image/shot.py "$SHOTS/00-boot.png" >/dev/null 2>&1 || true
    # 还是黑的就再截（深色像素太多说明屏还没亮）
    python3 - "$SHOTS/00-boot.png" <<'PY' || rm -f "$SHOTS/00-boot.png"
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("L")
dark = sum(1 for p in im.getdata() if p < 60)
sys.exit(0 if dark < im.width * im.height // 2 else 1)
PY
  fi
  sleep 0.25
  [ "$i" = 480 ] && { echo "开机超时，串口记录："; tail -20 "$LOG"; exit 1; }
done
grep '小屏' "$LOG" | head -1
CODE=$(sed 's/\x1b\[[0-9;]*m//g' "$LOG" | grep -o '口令 [0-9]\{4\}' | head -1 | cut -d' ' -f2)
CON=http://127.0.0.1:${QING_CONSOLE_PORT:-8080}
sleep 3

echo "== 家"
shot 01-home 1
echo "== 本地可逆的事：灯 → 一张卡"
say '把灯调到 30%'
shot 02-card 4
echo "== 远端的事：问人"
say '明天去北京的航班'
shot 03-ask 5
echo "== 屏上点 A（触摸暂算实体键）"
tap 554 700
shot 04-after-a 4
echo "== 设置：系统"
tap 194 727
shot 05-settings 2
echo "== 设置：权限"
tap 912 70
shot 06-perms 2
echo "== 设置：账本"
tap 1024 70
shot 07-ledger 2
echo "== 设置：记住的事"
say '记住我不吃香菜'
sleep 3
tap 1158 70
shot 08-memory 2
echo "== 回到家"
tap 194 558
shot 09-home-again 2
echo "== 卡流"
tap 194 643
shot 10-stream 2
echo "== 在听：按 A"
tap 194 558
say '/a'
shot 11-listening 1.5
say '/c'
sleep 1
echo "== 全部停下（控制台）"
curl -s -o /dev/null -X POST -H "X-Qing-Code: $CODE" "$CON/api/halt" || true
shot 12-halted 2
echo "== 按一下继续"
tap 815 445
shot 13-resumed 2
echo "== 关机"
say '/quit'
shot 14-off 0.4
echo "== 完。图在 $SHOTS/"
ls "$SHOTS"
