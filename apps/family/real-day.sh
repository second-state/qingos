#!/usr/bin/env bash
# 真模型跟家庭时光屏过一天（开发机，没有屏）：真服务端、真模型，按 real-day.txt 说话，记录在 image/out/family-real-day.log。
# key 在 .env 里（QING_MODEL_KEY），不进日志。
#
#   apps/family/real-day.sh [anthropic|openai:…]
set -uo pipefail
cd "$(dirname "$0")/../.."
if [ -f .env ]; then
  while IFS= read -r l || [ -n "$l" ]; do
    case $l in ''|'#'*) continue ;; esac
    k=${l%%=*}; v=${l#*=}; v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
    [ -n "${!k:-}" ] || export "$k=$v"
  done < .env
fi
[ -n "${QING_MODEL_KEY:-}" ] || { echo "要 QING_MODEL_KEY" >&2; exit 1; }
MODEL=${1:-anthropic}
PORT=8769
cargo build --quiet --release --bin qing || exit 1
scripts/build-apps.sh || exit 1
DATA=$(mktemp -d)
# app 的数据也放临时目录：上一遍嘴上加的提醒别带到这一遍。
export TMPDIR=$(mktemp -d)
pkill -f "server.py $PORT" 2>/dev/null || true
python3 apps/family/server/server.py $PORT "$DATA" > /dev/null 2>&1 & WEB=$!
trap 'kill $WEB 2>/dev/null; rm -rf "$DATA" "$TMPDIR"' EXIT
sleep 0.5
post() { curl -s -X POST "http://127.0.0.1:$PORT$1" -H 'content-type: application/json' -d "$2" > /dev/null; }
post /api/reminder '{"who":"妈妈","what":"吃降压药","at":"08:30","note":"饭后，一粒"}'
post /api/reminder '{"who":"爸爸","what":"量血压","at":"10:00"}'
post /api/reminder '{"who":"两人","what":"小明周五来吃饭","at":"18:00","repeat":"once","remind":false}'
mkdir -p image/out
LOG=image/out/family-real-day.log
echo "模型 $MODEL · 服务端 :$PORT · 约两分钟；记录在 $LOG"
QING_FAMILY_SERVER=http://127.0.0.1:$PORT \
  target/release/qing --app apps/family --app apps/weather --app apps/list --script apps/family/real-day.txt --db :memory: --model "$MODEL" 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' | grep -v "sk-" > "$LOG"
echo "== 回传到服务端的："
curl -s "http://127.0.0.1:$PORT/family/results.json"
echo
echo "== 完。看 $LOG"
