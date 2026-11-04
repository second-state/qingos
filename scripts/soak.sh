#!/usr/bin/env bash
# 连着跑的验法：开发机上起整台擎，假模型、假外网，一圈一圈地说话，跑 $MIN 分钟（默认 20）。
# 一圈是调灯、查天气、清单加和删、记住和忘掉、定一分钟的提醒、问今天做了什么。
# 每 30 秒记一次进程的内存、打开的文件、线程，存储和全文记录的大小，写进 image/out/soak.csv。
# 要对上：没崩、每一圈都答了；热身两分钟以后，内存、文件、线程不一直涨。
# 断电、升级失败退回在 QEMU 里验（image/powercut-test.sh、image/boot-fallback-test.sh），这里只看进程自己。
#
#   scripts/soak.sh            # 二十分钟
#   MIN=240 scripts/soak.sh    # 四个钟头
set -uo pipefail
cd "$(dirname "$0")/.."
MIN=${MIN:-20}
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh >/dev/null || exit 1
T=$(mktemp -d)
export TMPDIR=$T
WEB=8773
MSG_LOG=$T/msg.log python3 image/fakeweb.py $WEB & W=$!
OUT=image/out; mkdir -p "$OUT"
RAW=$OUT/soak.log CSV=$OUT/soak.csv
# 一圈约 15 秒。第一圈多两下 B：查天气、查日程第一次联网要人批准。
LOOPS=$((MIN * 60 / 15))
{
  echo "早上好"; echo "sleep 800"; echo "/b"; echo "sleep 1500"; echo "/b"; echo "sleep 2000"
  for i in $(seq "$LOOPS"); do
    cat <<EOF
把灯调到 $((i % 90 + 10))%
sleep 600
北京天气怎么样
sleep 1500
清单加牛奶$i
sleep 600
牛奶${i}买到了
sleep 600
记住第${i}圈的暗号是$RANDOM
sleep 600
忘了第${i}圈
sleep 600
提醒我一分钟后喝水
sleep 600
你今天都做了什么
sleep 7500
EOF
  done
} > "$T/script.txt"
QING_WEATHER_URL=http://127.0.0.1:$WEB/weather QING_GEOCODE_URL=http://127.0.0.1:$WEB/geo \
QING_CALENDAR_URL=http://127.0.0.1:$WEB/calendar.ics \
  target/debug/qing --db "$T/qing.db" --app apps/samples/light --app apps/samples/timer --app apps/samples/weather \
  --app apps/agenda --app apps/list --script "$T/script.txt" > "$RAW" 2>&1 & Q=$!
trap 'kill $Q $W 2>/dev/null; rm -rf "$T"' EXIT
echo "跑 $MIN 分钟，$LOOPS 圈；另开窗口 tail -f $CSV 看数"
echo "秒,内存KB,文件,线程,存储KB,全文记录个数,全文记录KB" > "$CSV"
t0=$SECONDS
while kill -0 $Q 2>/dev/null; do
  rss=$(ps -o rss= -p $Q | tr -d ' ')
  fds=$(lsof -p $Q 2>/dev/null | wc -l | tr -d ' ')
  thr=$(ps -M -p $Q 2>/dev/null | tail -n +2 | wc -l | tr -d ' ')
  db=$(du -k "$T/qing.db" 2>/dev/null | cut -f1)
  tn=$(find "$T/transcripts" -type f 2>/dev/null | wc -l | tr -d ' ')
  tk=$(du -sk "$T/transcripts" 2>/dev/null | cut -f1)
  [ -n "$rss" ] && echo "$((SECONDS - t0)),$rss,$fds,$thr,${db:-0},$tn,${tk:-0}" >> "$CSV"
  sleep 30
done
wait $Q; code=$?

fail=0
check() { if [ "$1" = 0 ]; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$RAW"; }
[ $code = 0 ]; check $? "正常退出（退出码 ${code}）"
! clean | grep -E "panicked|出了点问题" >/dev/null; check $? "没崩、没出错"
n=$(clean | grep -c "灯 → ")
[ "$n" -ge "$LOOPS" ]; check $? "每一圈都调了灯（$n / ${LOOPS}）"
n=$(clean | grep -c "北京现在晴")
[ "$n" -ge "$LOOPS" ]; check $? "每一圈都答了天气（$n / ${LOOPS}）"
# 热身两分钟以后第一个数和最后一个数比。内存多给 30% 和 10 MB 的余量：分配器不一定还给系统。
python3 -I - "$CSV" <<'PY' || fail=1
import csv, sys
rows = [r for r in csv.DictReader(open(sys.argv[1])) if int(r["秒"]) >= 120]
if len(rows) < 2:
    print("  FAIL 数太少，跑得不够两分钟以上"); sys.exit(1)
a, b = rows[0], rows[-1]
bad = 0
def chk(ok, what):
    global bad
    print(("  ok   " if ok else "  FAIL ") + what); bad += not ok
ra, rb = int(a["内存KB"]), int(b["内存KB"])
chk(rb <= ra * 1.3 + 10240, f"内存不一直涨：{ra // 1024} MB → {rb // 1024} MB")
chk(int(b["文件"]) - int(a["文件"]) <= 5, f"打开的文件不一直涨：{a['文件']} → {b['文件']}")
chk(int(b["线程"]) - int(a["线程"]) <= 5, f"线程不一直涨：{a['线程']} → {b['线程']}")
print(f"  存储 {a['存储KB']} KB → {b['存储KB']} KB，全文记录 {b['全文记录个数']} 个、{b['全文记录KB']} KB")
sys.exit(1 if bad else 0)
PY
[ $fail = 0 ] && echo "== 连着跑 $MIN 分钟没毛病" || { echo "== 有一项没过，看 $RAW 和 $CSV"; exit 1; }
