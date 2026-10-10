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

# 假服务端（家庭时光屏的子女那头）：虚拟机里通过 10.0.2.2 访问。上一轮没退干净的先杀，不然端口被占、提醒时间是旧的。
pkill -f 'fakeweb.py 8768' 2>/dev/null || true
python3 image/fakeweb.py 8768 > /dev/null 2>&1 & WEB=$!
export QING_CAP_ENV="QING_FAMILY_SERVER=http://10.0.2.2:8768"
# 开机。stdin 是 fifo，我们往里写就是在串口上打字。
( image/run.sh < "$FIFO" > "$LOG" 2>&1 ) &
QEMU=$!
exec 3> "$FIFO"
cleanup() { printf '/quit\n' >&3 2>/dev/null || true; sleep 2; kill $QEMU $WEB 2>/dev/null || true; exec 3>&- || true; rm -f "$FIFO"; }
trap cleanup EXIT

say() { printf '%s\n' "$1" >&3; }
# 点完歇一下：屏要先画出新的一页，下一下才点得到新页上的东西（手指没这么快）。
tap() { python3 image/touch.py "$1" "$2" >/dev/null; sleep 0.6; }
shot() { sleep "${2:-1.5}"; python3 image/shot.py "$SHOTS/$1.png"; }

echo "== 等开机（看串口上出现小屏那一行）；开机画面能截到就截几张"
n=0
for i in $(seq 480); do
  grep -q '小屏' "$LOG" 2>/dev/null && break
  if [ -S "$OUT/monitor.sock" ] && grep -q 'qinit' "$LOG" 2>/dev/null && [ "$n" -lt 4 ]; then
    n=$((n+1))
    python3 image/shot.py "$SHOTS/00-boot-$n.png" >/dev/null 2>&1 || true
    sleep 0.4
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
shot 02-card 2
echo "== 远端的事：问人"
say '明天去北京的航班'
shot 03-ask 5
echo "== 屏上点 A（触摸暂算实体键）"
tap 554 700
shot 04-after-a 4
echo "== 设置：入口列表"
tap 194 727
shot 05-settings 2
echo "== 设置：权限（点进去，再回来）"
tap 598 543
shot 06-perms 2
tap 452 70
echo "== 设置：账本"
tap 1033 180
shot 07-ledger 2
echo "== 账本：手指往上拖，列表跟着走"
python3 image/drag.py 800 650 800 200 >/dev/null
shot 21-ledger-dragged 1.5
echo "== 按住「家」不松：按下去的样子（凹进去）"
( python3 image/drag.py 194 558 194 558 2.5 >/dev/null ) &
shot 22-pressed 1
sleep 2
tap 452 70
echo "== 设置：记住的事"
say '记住我不吃香菜'
sleep 3
tap 1033 300
shot 08-memory 2
tap 452 70
echo "== 设置：模型"
tap 598 300
shot 20-model 2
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
# 不按 C：没在问的时候按 C 是静音，静音了后面说话它就不理了。等它自己收听。
sleep 9
echo "== 全部停下（控制台）"
curl -s -o /dev/null -X POST -H "X-Qing-Code: $CODE" "$CON/api/halt" || true
shot 12-halted 2
echo "== 按一下继续"
tap 815 482
shot 13-resumed 2
echo "== 家庭时光屏：同步（远端，问一次，按 B）"
say '同步一下'
sleep 3
tap 815 700
shot 15-family-sync 3
echo "== 家：照片和今天的清单（第一个 tick 之后）"
tap 194 558
for i in $(seq 90); do grep -qE '同步好了|家里的照片' "$LOG" 2>/dev/null && break; sleep 1; done
sleep 65
shot 16-family-home 1
echo "== 到点：提醒卡（等下一条到点）"
for i in $(seq 150); do grep -q '该吃降压药了' "$LOG" 2>/dev/null && break; sleep 1; done
tap 194 643
shot 17-family-reminder 2
echo "== 屏上点「已完成」"
say '已完成'
shot 18-family-done 3
echo "== 家按版面摆：清单占一边，照片槽空着（在听时按 C 回空闲）"
say '/c'
sleep 2
tap 194 558
shot 23-family-layout 2
echo "== 系统日志里 family 那几行（排错用）"
curl -s -H "X-Qing-Code: $CODE" "$CON/api/syslog" | grep -E 'family' | tail -8 || true
echo "== 设置：app 页"
tap 194 727
tap 1033 420
sleep 1
shot 19-apps 2
echo "== 关机"
say '/quit'
shot 14-off 0.3
echo "== 完。图在 $SHOTS/"
ls "$SHOTS"
