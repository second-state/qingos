#!/usr/bin/env bash
# 给小黄鸭换一个策略（ADR 0028）：把开发机上的 .onnx 传到鸭子上，再叫它用。鸭子先查过，不行不换，还用原来的。
# 鸭子要站好、停下。换了重启还在。说「原来的」退回跟着装来的那个。
#
#   QING_CODE=口令 scripts/duck-policy.sh walk 新的走路.onnx     # 传上去，用它
#   QING_CODE=口令 scripts/duck-policy.sh walk 原来的            # 退回
#   QING_CODE=口令 scripts/duck-policy.sh                        # 看每个用的哪个
#
# 鸭子的地址是 QING_HOST（默认 qing.local）。策略的名字：walk getup sitstand pick roulade kick-left kick-right roller。
set -euo pipefail
HOST=${QING_HOST:-qing.local}
: "${QING_CODE:?要控制台口令：QING_CODE=...}"
call() { curl -sS -m 30 -H "X-Qing-Code: $QING_CODE" "http://$HOST/api/call" -d "$1"; echo; }
if [ $# -eq 0 ]; then
  call '{"tool":"duck.policy","args":{}}'
  exit
fi
NAME=$1
FILE=${2:?第二个是 .onnx 文件，或者「原来的」}
if [ "$FILE" = 原来的 ]; then
  call "{\"tool\":\"duck.policy\",\"args\":{\"name\":\"$NAME\",\"use\":\"原来的\"}}"
  exit
fi
# 鸭子按名字找传来的文件：in-<XGO 的文件名>。
case $NAME in
  walk) F=xgoduck_walk ;; getup) F=xgoduck_getup ;; sitstand) F=xgoduck_sitstand ;; pick) F=xgoduck_pick ;;
  roulade) F=xgoduck_roulade ;; kick-left) F=xgoduck_ballkick_left ;; kick-right) F=xgoduck_ballkick_right ;; roller) F=xgoduck_roller ;;
  *) echo "没有 $NAME 这个策略" >&2; exit 1 ;;
esac
curl -sS -m 60 -H "X-Qing-Code: $QING_CODE" --data-binary "@$FILE" "http://$HOST/api/apps/file?app=duck&name=$F.onnx"; echo
call "{\"tool\":\"duck.policy\",\"args\":{\"name\":\"$NAME\",\"use\":\"传来的\"}}"
