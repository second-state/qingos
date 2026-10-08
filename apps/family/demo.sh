#!/usr/bin/env bash
# 家庭时光屏的一遍：假模型、假服务端，约三分钟。检查那条线通不通：下发 → 同步 → 到点提醒 → 已完成 → 回传。
#
#   apps/family/demo.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
cargo build --quiet --release --bin qing
scripts/build-apps.sh
export TMPDIR=$(mktemp -d)
OUT=image/out; mkdir -p "$OUT"
python3 image/fakeweb.py 8768 & WEB=$!
trap 'kill $WEB 2>/dev/null; rm -rf "$TMPDIR"' EXIT
sleep 0.5
LOG=$OUT/family.log
echo "跑着呢，约三分钟（等两条提醒到点）；tail -f $LOG 能看进度。"
QING_FAMILY_SERVER=http://127.0.0.1:8768 \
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
expect "妈妈，该吃降压药了"
expect "已完成：妈妈吃降压药"
expect "爸爸，该量血压了"
expect "再提醒：量血压"
echo "== 回传到了服务端"
R=$(curl -s http://127.0.0.1:8768/family/results.json)
echo "  服务端收到：$R"
if python3 -c 'import json,sys; r=json.loads(sys.argv[1]); sys.exit(0 if any(x.get("id")=="r1" and x.get("action")=="done" for x in r) else 1)' "$R"; then echo "  ok   r1 已完成回传了"; else echo "  FAIL 没回传 r1"; fail=1; fi
[ "$fail" = 0 ] && echo "== 一条线全通" || { echo "== 有没过的，看 $LOG"; exit 1; }
