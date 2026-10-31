#!/usr/bin/env bash
# 家庭时光屏巡礼：真服务端 + QEMU，按设计稿的场景走一遍，每一步截图到 image/out/family-shots/。
# 子女端先种好数据（两条一会儿就到点的提醒、一条备忘、一张照片），设备开机同步，到点提醒，点「已完成」，换三种版面。
#
#   apps/family/tour.sh            # 要 PRODUCT=family-display image/docker/build.sh 出过镜像。约四分钟
set -uo pipefail
cd "$(dirname "$0")/../.."
OUT=image/out
SHOTS=$OUT/family-shots
rm -rf "$SHOTS"; mkdir -p "$SHOTS"
LOG=$OUT/family-tour.log
FIFO=$OUT/family-tour.fifo
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock" "$OUT/said.wav"; mkfifo "$FIFO"
DATA=$(mktemp -d)
PORT=8768
SRV=http://127.0.0.1:$PORT

pkill -f "fakeweb.py $PORT" 2>/dev/null || true
SERVER_LOG=$OUT/family-server.log
. apps/family/with-server.sh

# 子女端种数据：提醒时间按"现在"算，开机加同步约一分半，第一条两分半后到点，第二条四分钟后。
T1=$(python3 -c 'import datetime;print((datetime.datetime.now()+datetime.timedelta(minutes=3)).strftime("%H:%M"))')
T2=$(python3 -c 'import datetime;print((datetime.datetime.now()+datetime.timedelta(minutes=5)).strftime("%H:%M"))')
post /api/reminder "{\"who\":\"妈妈\",\"what\":\"吃降压药\",\"at\":\"$T1\",\"note\":\"饭后，一粒\"}"
post /api/reminder "{\"who\":\"爸爸\",\"what\":\"量血压\",\"at\":\"$T2\"}"
post /api/reminder '{"who":"两人","what":"小明周五来吃饭","at":"18:00","repeat":"once","remind":false,"note":"记得买菜"}'
post /api/settings '{"snooze_minutes": 15}'
# 一张照片（apps/family/assets/sample-couple.jpg，从设计图里切的）。
curl -s -X POST "$SRV/api/photo?name=couple.jpg&caption=%E5%9B%BD%E5%BA%86%E5%9C%A8%E8%A5%BF%E6%B9%96" -H "Authorization: Bearer $KID" -H 'Content-Type: image/jpeg' --data-binary @apps/family/assets/sample-couple.jpg > /dev/null
echo "种好了：$T1 妈妈吃降压药，$T2 爸爸量血压，一条备忘，一张照片。子女端 $SRV/"

# 设备拿配对码换口令：第一次同步时做。
export QING_CAP_ENV="QING_FAMILY_SERVER=http://10.0.2.2:$PORT QING_FAMILY_CODE=$PAIR"
( image/run.sh < "$FIFO" > "$LOG" 2>&1 ) &
QEMU=$!
exec 3> "$FIFO"
# 关机那步之后 QEMU 已经走了，再往管道写会收到 SIGPIPE：忽略它，不然脚本退 141。
cleanup() { trap '' PIPE; printf '/quit\n' >&3 2>/dev/null || true; sleep 2; kill $QEMU $WEB 2>/dev/null || true; exec 3>&- || true; rm -f "$FIFO"; rm -rf "$DATA"; }
trap cleanup EXIT
say() { printf '%s\n' "$1" >&3; }
tap() { python3 image/touch.py "$1" "$2" >/dev/null; sleep 0.6; }
hold() { HOLD=1.2 python3 image/touch.py "$1" "$2" >/dev/null; sleep 0.8; }
shot() { sleep "${2:-1.5}"; python3 image/shot.py "$SHOTS/$1.png"; }
waitlog() { for i in $(seq "${2:-120}"); do grep -q "$1" "$LOG" 2>/dev/null && return 0; sleep 1; done; echo "等不到：$1"; return 1; }

echo "== 等开机"
for i in $(seq 480); do grep -q '小屏' "$LOG" 2>/dev/null && break; sleep 0.25; done
sleep 3
echo "== 同步（远端，问一次，按 B 以后都行）"
say '同步一下'
sleep 3
tap 815 700
waitlog '同步好了' 60
echo "== 等第一个 tick 把卡钉上（最多一分钟）"
waitlog 'tick 1' 90
sleep 2
tap 194 558
echo "== 先在设置 → 屏幕里选「时间优先」（状态盘上可能留着上一轮选的）"
hold 640 400
sleep 1
tap 1033 540
sleep 1
tap 1190 329
sleep 0.5
tap 194 558
shot 01-clock-hub 2
echo "== 点「今天的事情」，打开 app 交的页，再点系统栏的回主屏（先等天气卡钉上，画面别在重排）"
sleep 6
tap 300 700
shot 01b-today-open 2
tap 125 57
sleep 1
echo "== 子女端看到设备同步过了"
kidget /api/state | python3 -c 'import json,sys; s=json.load(sys.stdin); d=s["family"]["devices"][0]; print("  设备", d["name"], "在线" if d["online"] else "离线", "报的版本", d["version"], "现在第", s["version"], "版")'
echo "== 点「今天的事情」里的一条看详情"
tap 300 700
sleep 1
tap 600 345   # 第一条（顶上多了「全部 / 爸爸 / 妈妈」一行小切换钮，条目从 310 起）
shot 02-detail 2
# 详情卡第三个按钮是「返回」：回到页；再点系统栏的回主屏。
tap 850 573
sleep 1
shot 02b-back-to-page 1
tap 125 57
sleep 1
echo "== 长按进设置 → 屏幕，换成照片优先"
hold 640 400
sleep 1
shot 03-settings 1
tap 1033 540
shot 04-screen-page 1.5
tap 1190 450
sleep 0.5
tap 194 558
shot 05-photo-first 2
echo "== 再换农历优先"
hold 640 400
sleep 1
tap 1033 540
sleep 1
tap 1190 571
sleep 0.5
tap 194 558
shot 06-lunar-first 2
echo "== 换回时间优先"
hold 640 400
sleep 1
tap 1033 540
sleep 1
tap 1190 329
sleep 0.5
tap 194 558
echo "== 等到点：提醒盖在版面上"
waitlog '该吃降压药了' 240
shot 07-reminder 4
echo "== 点「已完成」（卡居中：绿按钮在左半）"
tap 458 527
shot 08-done 3
echo "== 第二条：稍后提醒"
waitlog '该量血压了' 200
shot 09-reminder-2 4
tap 794 527
shot 10-snoozed 3
echo "== 子女捎话：屏上弹出来，点「看到了」"
post /api/message '{"text":"周五我回来吃饭，别做太多菜"}'
say '同步一下'
sleep 5
shot 11-message 4
tap 640 527
sleep 2
say '同步一下'
sleep 4
kidget /api/state | python3 -c 'import json,sys; m=json.load(sys.stdin)["messages"]; print("  子女端看到：", [(x["text"], x.get("seen_at")) for x in m])'
echo "== 回传"
say '同步一下'
sleep 4
kidget /api/state | python3 -c 'import json,sys; s=json.load(sys.stdin); print("  回传：", [(x["action"], x["id"]) for x in s["results"]]); print("  今天：", [(x["what"], x["state"]) for x in s["today"]])'
echo
echo "== 关机"
say '/quit'
sleep 3
echo "== 音箱放了什么（QEMU 把播放录在 said.wav；提醒和捎话的声音是子女端合成的）"
python3 - "$OUT/said.wav" "$SHOTS/said.wav" <<'PY'
import struct, sys, wave
b = open(sys.argv[1], 'rb').read()[44:]          # QEMU 被杀时头里的长度是 0，自己按 44100 Hz 立体声 16 位读
n = len(b) // 4 * 4
s = struct.unpack('<%dh' % (n // 2), b[:n])
loud = [i for i in range(0, len(s), 2) if abs(s[i]) > 300]
secs = len(loud) / 44100
print('  有声音的时间约 %.1f 秒%s' % (secs, '' if secs > 0.5 else '——没响'))
if loud:
    a, z = max(0, loud[0] - 44100), min(len(s), loud[-1] + 44100)
    a -= a % 2; z -= z % 2
    w = wave.open(sys.argv[2], 'wb'); w.setnchannels(2); w.setsampwidth(2); w.setframerate(44100)
    w.writeframes(struct.pack('<%dh' % (z - a), *s[a:z])); w.close()
    print('  剪出来放在', sys.argv[2])
PY
echo "== 完。图在 $SHOTS/"
ls "$SHOTS"
