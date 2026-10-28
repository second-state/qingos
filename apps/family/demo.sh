#!/usr/bin/env bash
# 家庭时光屏的一遍：假模型、真服务端（family-moments/server，和擎的仓库平级），约三分钟。检查那条线通不通：下发 → 同步 → 到点提醒 → 已完成 → 回传。
#
#   apps/family/demo.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
cargo build --quiet --release --bin qing
scripts/build-apps.sh
export TMPDIR=$(mktemp -d)
OUT=image/out; mkdir -p "$OUT"
# 真服务端：子女建家庭、设两条一会儿就到点的提醒、捎一句话、录一段两秒的语音；设备拿配对码配对。
PORT=8768
DATA=$(mktemp -d)
FAMILY_VOICE=off
. apps/family/with-server.sh
trap 'kill $WEB 2>/dev/null; rm -rf "$TMPDIR" "$DATA"' EXIT
T1=$(python3 -c 'import datetime;print((datetime.datetime.now()+datetime.timedelta(minutes=1)).strftime("%H:%M"))')
T2=$(python3 -c 'import datetime;print((datetime.datetime.now()+datetime.timedelta(minutes=3)).strftime("%H:%M"))')
post /api/reminder "{\"who\":\"妈妈\",\"what\":\"吃降压药\",\"at\":\"$T1\"}"
post /api/reminder "{\"who\":\"爸爸\",\"what\":\"量血压\",\"at\":\"$T2\"}"
post /api/reminder '{"who":"两人","what":"周五小明来吃饭","at":"18:00","repeat":"once","remind":false}'
post /api/message '{"text":"周五我回来吃饭"}'
# 语音捎话：两秒的 16 kHz 单声道 WAV（440 Hz 的音），和手机上录的一个格式。
python3 -c 'import wave,math,struct,sys
w=wave.open(sys.argv[1],"wb");w.setnchannels(1);w.setsampwidth(2);w.setframerate(16000)
w.writeframes(b"".join(struct.pack("<h",int(8000*math.sin(2*math.pi*440*i/16000))) for i in range(32000)));w.close()' "$TMPDIR/voice.wav"
curl -s -X POST "$SRV/api/voice" -H "Authorization: Bearer $KID" -H 'content-type: audio/wav' --data-binary "@$TMPDIR/voice.wav" > /dev/null
LOG=$OUT/family.log
echo "跑着呢，约三分钟（等两条提醒到点）；tail -f $LOG 能看进度。"
QING_FAMILY_SERVER=$SRV QING_FAMILY_CODE=$PAIR \
  target/release/qing --app apps/family --script apps/family/demo.txt --db :memory: 2>&1 | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$LOG"

fail=0
expect() { if grep -qF -- "$1" "$LOG"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
echo "== 同步：远端，问一次"
expect "要联网同步子女设的提醒和照片，允许吗"
expect "同步好了"
echo "== 今天的提醒"
expect "今天还有"
echo "== 嘴上加一条、撤销"
expect "记下了，每天八点提醒妈妈吃药"
expect "提醒去掉了"
echo "== 捎话：不可逆"
expect "给子女捎句话：妈妈今天挺好"
echo "== 到点提醒、已完成、稍后"
expect "该吃降压药了"
expect "已完成：妈妈吃降压药"
expect "该量血压了"
expect "再提醒：量血压"
echo "== 配对、捎话"
expect "配对好了：我们家"
expect "小明捎话"
expect "小明发来一段话（2 秒）"
echo "== 回传到了服务端，子女端看到的"
R=$(kidget /api/state)
check() { if python3 -c "import json,sys; s=json.loads(sys.argv[1]); sys.exit(0 if ($2) else 1)" "$R"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
check "设备配对了、同步到最新" 's["family"]["devices"] and s["family"]["devices"][0]["synced"]'
check "妈妈吃降压药：已确认完成" 'any(t["what"]=="吃降压药" and t["state"]=="done" for t in s["today"])'
check "爸爸量血压：稍后再提醒" 'any(t["what"]=="量血压" and t["state"]=="snoozed" for t in s["today"])'
check "爸妈看到了捎话" 's["messages"][0].get("seen_at")'
check "爸妈听了语音" 'any(m.get("secs")==2 and m.get("seen_at") for m in s["messages"])'
check "爸妈捎的话到了" 'any(r["action"]=="message" and "挺好" in (r.get("text") or "") for r in s["results"])'
check "回传不重复" 'len([r for r in s["results"] if r["action"]=="done"])==1'
[ "$fail" = 0 ] && echo "== 一条线全通" || { echo "== 有没过的，看 $LOG"; exit 1; }
