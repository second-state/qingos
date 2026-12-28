#!/usr/bin/env bash
# 七场景彩排：在开发机上按 demo-day.txt 走一遍“它的一天”，检查每个场景该说的话都说了。
# 假模型、假外网（image/fakeweb.py 冒充天气和消息通道），不花钱不联网。
set -uo pipefail
cd "$(dirname "$0")"
# Mac 上没有 timeout（brew 的 coreutils 叫 gtimeout）；都没有就不限时，脚本跑完 qing 自己会退出。
if ! command -v timeout >/dev/null; then
  if command -v gtimeout >/dev/null; then timeout() { gtimeout "$@"; }; else timeout() { shift; "$@"; }; fi
fi
cargo build --quiet --bin qing
scripts/build-apps.sh
# app 的数据在开发机上落在 $TMPDIR/qing-data：彩排用自己的一份，清单从空的开始，也不清掉 talk.sh 里攒的。
export TMPDIR=$(mktemp -d)
OUT=image/out; mkdir -p "$OUT"
MSG_LOG=$OUT/day-messages.log; rm -f "$MSG_LOG"
MSG_LOG=$MSG_LOG python3 image/fakeweb.py 8767 & WEB=$!
trap 'kill $WEB 2>/dev/null; rm -rf "$TMPDIR"' EXIT
sleep 0.5
LOG=$OUT/day.log
echo "跑着呢，一天走完要两分钟左右（里面有一处等一分钟的闹钟）；另开个窗口 tail -f $LOG 能看进度。"
QING_WEATHER_URL=http://127.0.0.1:8767/weather QING_GEOCODE_URL=http://127.0.0.1:8767/geo \
QING_MESSAGE_URL=http://127.0.0.1:8767/message QING_MESSAGE_KIND=bark QING_CALENDAR_URL=http://127.0.0.1:8767/calendar.ics \
  timeout 200 target/debug/qing --app apps/samples/light --app apps/samples/timer --app apps/samples/flight --app apps/samples/order --app apps/samples/miles --app apps/samples/weather --app apps/samples/message --app apps/agenda --app apps/list --script demo-day.txt --db "$TMPDIR/qing.db" 2>&1 | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$LOG"

fail=0
expect_not() { if grep -qF -- "$1" "$LOG"; then echo "  FAIL 不该有：$1"; fail=1; else echo "  ok   没有：$1"; fi; }
expect() { if grep -qF -- "$1" "$LOG"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
expect_any() { for w in "$@"; do if grep -qF -- "$w" "$LOG"; then echo "  ok   $w"; return; fi; done; echo "  FAIL $1（或 $2）"; fail=1; }
echo "== 07:00 早上好 → 简报：日程 + 天气（第一次联网要允许）"
expect "要联网查日程，允许吗"
expect "要联网查天气，允许吗"
expect "早上好，dragon。"
expect "上午十点产品周会"
expect "北京现在晴，二十三度"
echo "== 07:05 调灯 → 本地闭环"
expect "灯 → 30%"
expect "blink"
echo "== 09:30 航班 → 远端、工具、权限（B 常设）"
expect "要联网查航班，允许吗"
expect "下周去东京最早一班C A 一三零二"
expect "最便宜的两班是M U 五一零二一千四百二十块，C A 一三零二一千六百八十块"
expect "三十分钟后提醒你：去机场"
echo "== 09:35 日程 app：第二个能力不再问；明天"
# 假日历把站会放在 8 分钟后；要是正好在产品周会（10:00）开着的时候跑，"几点开会"答正在开的那个也对。
expect_any "站会，今天" "产品周会，今天"
expect "明天两个安排：全天交房租，上午九点半牙医。"
echo "== 09:30 多 agent：旅行助手自己的身份和权限"
expect "旅行助手要联网查航班，允许吗"
expect "后天去上海最早一班C A 一三零二"
expect "旅行助手不能点外卖并付款。"
expect "agent:旅行助手"
echo "== 09:32 用你的账户 → 最小授权（A 这一次）"
expect "要用你的航空账户查里程，允许吗"
expect "你的航空里程有二万三千四百五十。"
echo "== 12:00 门口有人 → 外设接入"
expect "script: 门口有人"
expect "◆ 门口有人"
echo "== 12:05 日程 app 自己推卡：开会前提醒"
expect "分钟后站会，在线上。"
expect "[知道了] [再提醒我]"
expect "agenda got the action snooze"
# 9:50 到 10:00 之间跑，产品周会（10:00）和站会在同一个 tick 里都提醒，"再提醒我"答的是后提醒的那个。
expect_any "好，站会开始前再提醒。" "好，产品周会开始前再提醒。"
echo "== 18:00 上次那家 → 本机记忆 + 实体键"
expect "点一份麻辣烫并付款，确认吗？按确认键。"
expect "下单了，麻辣烫"
# 守门人放行写一行日志：谁、替谁、谁按的键（docs/adr/0023）。
expect "[guard] order.place · 点了麻辣烫，35 分钟到 · permanent · agent:qing for user:dragon · user:dragon pressed the key"
echo "== 15:00 清单 app：本地、可逆、有数据"
expect "加了牛奶。"
expect "去掉了牛奶。"
expect "清单上两样：鸡蛋、牛奶。"
echo "== 22:00 回溯：最近做过从全文记录里读"
expect "最近做了："
expect "点了麻辣烫，35 分钟到"
expect "订一份上次那家的外卖"
# 「上次那家」对上了麻辣烫：同一句确认问了两次。
n=$(grep -cF -- "点一份麻辣烫并付款，确认吗？按确认键。" "$LOG"); if [ "$n" -ge 2 ]; then echo "  ok   上次那家是麻辣烫"; else echo "  FAIL 上次那家没对上麻辣烫"; fail=1; fi
echo "== 22:02 记忆：记住、忘掉"
expect "记住了：我家在杭州"
expect "忘了关于我家在杭州的"
expect "记住了：小明不吃辣"
echo "== 22:05 全部停下"
expect "都停了，不做。"
expect "都停了。按一下键继续。"
expect_not "灯 → 10%"
expect "继续。"
if [ "$fail" = 0 ]; then echo "== 七个场景全过"; rm -f "$LOG" "$MSG_LOG"; else echo "== 有失败，记录在 $LOG" >&2; fi
exit $fail
