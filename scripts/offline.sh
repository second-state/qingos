#!/usr/bin/env bash
# 断网的验法：开发机上起整台擎，模型指到假的 Claude（image/fakeweb.py），中间隔一个能切换的网关。
# 网关有三个样子：通（照转）、拒（连上就断，像路由器回了 RST）、吊（连上不回话，像 Wi‑Fi 掉了包全丢）。
# 要对上：
#   1. 通的时候问航班，假的 Claude 答。
#   2. 吊着：问一句，有限的时间里说一句「没网」的话，不念出链接和英文的报错；本地的灯照样调。
#   3. 拒着：很快说一句「没网」的话。
#   4. 通回来：不重启，下一句又答了。
# 不要网、不要 key，约两分钟。
#
#   scripts/offline.sh
set -uo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet --bin qing || exit 1
scripts/build-apps.sh >/dev/null || exit 1
T=$(mktemp -d)
export TMPDIR=$T
WEB=8771 GATE=8772
MSG_LOG=$T/msg.log python3 image/fakeweb.py $WEB & W=$!
MODE=$T/mode; echo up > "$MODE"
# 网关：每来一个连接读一次 $MODE。
python3 -I - "$GATE" "$WEB" "$MODE" <<'PY' & G=$!
import socket, sys, threading, time
gate, web, mode = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
def pipe(a, b):
    try:
        while (d := a.recv(65536)):
            b.sendall(d)
    except OSError:
        pass
    finally:
        for s in (a, b):
            try: s.shutdown(socket.SHUT_RDWR)
            except OSError: pass
def serve(c):
    m = open(mode).read().strip()
    if m == "refuse":
        c.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b"\x01\0\0\0\0\0\0\0")
        c.close()
    elif m == "hang":
        time.sleep(600)
    else:
        u = socket.create_connection(("127.0.0.1", web))
        threading.Thread(target=pipe, args=(c, u), daemon=True).start()
        pipe(u, c)
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", gate)); s.listen(16)
while True:
    c, _ = s.accept()
    threading.Thread(target=serve, args=(c,), daemon=True).start()
PY
FIFO=$T/in; mkfifo "$FIFO"
LOG=image/out/offline.log; mkdir -p image/out
QING_MODEL_KEY=sk-offline-test \
  target/debug/qing --db "$T/qing.db" --app apps/samples/light --app apps/samples/flight \
  --model "anthropic:claude-haiku-4-5@http://127.0.0.1:$GATE/anthropic" < "$FIFO" 2>&1 \
  | perl -pe 'BEGIN{$|=1} s/\e\[[0-9;]*m//g' > "$LOG" & Q=$!
exec 3>"$FIFO"
trap 'exec 3>&-; kill $Q $W $G 2>/dev/null; rm -rf "$T"' EXIT
sleep 3

fail=0
check() { if [ "$1" = 0 ]; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
# 说一句，等日志里第 n 次出现某段话，最多等 $3 秒。返回用了几秒（$took）。
say() { echo "$1" >&3; }
wait_for() { # 找的话 次数 最多几秒
  local t0=$SECONDS
  while [ $((SECONDS - t0)) -lt "$3" ]; do
    [ "$(grep -cF -- "$1" "$LOG")" -ge "$2" ] && { took=$((SECONDS - t0)); return 0; }
    sleep 0.5
  done
  took=$3; return 1
}
# 「没网」的话：只认最后一句回答（◆ 开头）。
last_said() { grep "◆" "$LOG" | tail -1; }
offline_ok() { last_said | grep -F "网断了" >/dev/null && ! last_said | grep -E "https?://|127\.0\.0\.1|error|request" >/dev/null; }

echo "== 通：问航班，假的 Claude 答"
say "查后天去上海的航班"
wait_for "允许吗" 1 15 && say "/b"
wait_for "（假的 Claude）" 1 20; check $? "假的 Claude 答了（${took} 秒）"

echo "== 吊：连上不回话"
echo hang > "$MODE"
n=$(grep -c "◆" "$LOG")
say "查后天去北京的航班"
wait_for "◆" $((n + 1)) 90; r=$?
check $r "说了一句话（${took} 秒）"
[ "$took" -le 25 ]; check $? "不超过 25 秒（${took} 秒）"
offline_ok; check $? "说的是没网，不念链接和英文报错：$(last_said)"
say "灯调到30"
wait_for "灯 → 30%" 1 5; check $? "没网时本地的灯照样调（${took} 秒）"

echo "== 拒：连上就断"
echo refuse > "$MODE"
n=$(grep -c "◆" "$LOG")
say "查后天去北京的航班"
wait_for "◆" $((n + 1)) 60; check $? "说了一句话（${took} 秒）"
[ "$took" -le 5 ]; check $? "不超过 5 秒（${took} 秒）"
offline_ok; check $? "说的是没网：$(last_said)"

echo "== 通回来：不重启"
echo up > "$MODE"
n=$(grep -cF "（假的 Claude）" "$LOG")
say "查后天去上海的航班"
wait_for "（假的 Claude）" $((n + 1)) 20; check $? "又答了（${took} 秒）"

say "/quit"; sleep 1
! grep -E "panicked" "$LOG" >/dev/null; check $? "没崩"
[ $fail = 0 ] && echo "== 断网、回来都对" || { echo "== 有一项没过，看 $LOG"; exit 1; }
