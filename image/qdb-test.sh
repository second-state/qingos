#!/usr/bin/env bash
# 调试工具（ADR 0055）在 QEMU 里的验收：控制台的 MCP 入口和 qdb.run 的隔离。镜像的内核要带 Landlock 和 seccomp。三次开机：
#   一、开发者模式：经 /mcp 列工具、读日志、跑只读的命令。看它是谁、读得到什么、写不写得了、key 读不读得到、守门人的日志。
#   二、不开开发者模式：没有 /mcp。
#   三、开发者模式，内核命令行关掉 Landlock（lsm=lockdown）：隔离做不成，qdb.run 不跑。
#
#   ARCH=riscv64 image/qdb-test.sh                       # 镜像在 image/out/musepipro；纯模拟，慢
#   QING_OUT=<产品仓库>/out/image-musepipro ARCH=riscv64 image/qdb-test.sh   # 路径太深时给一个短路径的软链接
#   image/qdb-test.sh                                    # arm64，镜像在 image/out/unoq。要带工具盘：PRODUCT=workspace ARCH=arm64 image/docker/build.sh
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
ARCH=${ARCH:-arm64}
case "$ARCH" in
  arm64)   OUT=${QING_OUT:-image/out/unoq};      SLOW=1 ;;
  riscv64) OUT=${QING_OUT:-image/out/musepipro}; SLOW=8 ;;
  *) echo "ARCH 写 arm64 或 riscv64" >&2; exit 2 ;;
esac
export QING_OUT=$OUT
# 临时文件放短路径：macOS 上 UNIX socket 的路径不能超过 104 字节，产品仓库的 worktree 里 out/ 太深。
W=$(mktemp -d)
N=0
CODE=
LOG=$W/qdb-0.log
FIFO=$W/fifo
STATE=$W/state.img
KEY=qing-qdb-test-key
CPORT=8082
Q=
trap 'kill $Q 2>/dev/null; pkill -f "hostfwd=tcp:127.0.0.1:$CPORT" 2>/dev/null; cp "$W"/qdb-*.log "$OUT"/ 2>/dev/null; rm -rf "$W"' EXIT

fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
# QEMU 自己退了就不等了（常见的原因：输出目录的路径太长，UNIX socket 超过 104 字节。用短路径的软链接当 QING_OUT）。
wait_for() { for _ in $(seq $(($2 * SLOW))); do clean | grep -q -- "$1" && return 0; kill -0 "$Q" 2>/dev/null || return 1; sleep 1; done; return 1; }
state() {  # 新的状态盘，里面放一份 Wi‑Fi 的口令（qdb.run 不该读得到）和一个普通文件
  local d; d=$(mktemp -d); printf '%s\n' "$KEY" > "$d/wifi.key"; printf 'plain-file\n' > "$d/plain.txt"
  # 连上过的网：开机时加密（ADR 0083）。遮口令时从这份里读，和真设备一样。
  printf '[["qing-test","%s"]]' "$KEY" > "$d/wifi-known.json"
  chmod 600 "$d/wifi.key" "$d/wifi-known.json" "$d/plain.txt"
  rm -f "$STATE"; truncate -s 300M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$d" "$STATE"; rm -rf "$d"
}
boot() {  # 开一次机，等到能说话。$1 是给 run.sh 的环境变量
  N=$((N + 1)); LOG=$W/qdb-$N.log
  rm -f "$FIFO"; mkfifo "$FIFO"
  ( env $1 QING_STATE=$STATE QING_CONSOLE_PORT=$CPORT QING_MONITOR="$W/mon.sock" QING_QMP="$W/qmp.sock" ARCH=$ARCH image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  wait_for "type a sentence" 150 || return 1
  CODE=; CODE=$(clean | grep -ao 'password [0-9]\{4,8\}' | head -1 | cut -d' ' -f2)
  [ -n "$CODE" ]
}
halt() { printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-; }
CON=http://127.0.0.1:$CPORT
ID=0
# 调 MCP 的一个方法，回 HTTP 状态码，回的内容在 $W/reply.json
rpc() { ID=$((ID + 1)); curl -s -m 120 -o "$W/reply.json" -w '%{http_code}' -X POST "$CON/mcp" -H "Authorization: Bearer $CODE" -H 'content-type: application/json' \
  --data-binary "$(python3 -I -c 'import json,sys; print(json.dumps({"jsonrpc":"2.0","id":int(sys.argv[1]),"method":sys.argv[2],"params":json.loads(sys.argv[3])}))' "$ID" "$1" "$2")"; }
# 跑一条命令，把 stdout 印出来
run() { rpc tools/call "$(python3 -I -c 'import json,sys; print(json.dumps({"name":"qdb.run","arguments":{"command":sys.argv[1]}}))' "$1")" >/dev/null
  python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1]))["result"]; print(r["content"][0]["text"] if r.get("isError") else r["structuredContent"]["result"]["stdout"], end="")' "$W/reply.json"; }
reply_has() { grep -q -- "$1" "$W/reply.json"; }

echo "== 一、开发者模式：MCP 的入口和 qdb.run"
state
check "开机（开发者模式）" boot QING_DEV=1
check "列得出工具" test "$(rpc tools/list '{}')" = 200
for t in qdb.log qdb.snapshot qdb.reboot qdb.push qdb.run; do check "  有 $t" reply_has "\"$t\""; done
rpc tools/call '{"name":"qdb.log","arguments":{"which":"boot","lines":50}}' >/dev/null
check "qdb.log 读得到开机的日志" reply_has "== runtime =="
out=$(run 'id -u; grep -E "CapEff|NoNewPrivs|Seccomp:" /proc/self/status')
check "专用的普通用户，只有两个权能，过了 seccomp" test "$(echo "$out" | tr -s '\t\n' '  ')" = "1040 CapEff: 0000000400000004 NoNewPrivs: 1 Seccomp: 2 "
out=$(run 'cat /var/qing/plain.txt; dmesg | wc -l; ls /sys/class/net | tr "\n" " "')
check "读得到只有 root 能读的普通文件" sh -c 'echo "$1" | grep -q plain-file' _ "$out"
check "读得到内核日志" sh -c '[ "$(echo "$1" | sed -n 2p)" -gt 10 ]' _ "$out"
check "看得到设备的网卡" sh -c 'echo "$1" | grep -q "eth0\|wlan0"' _ "$out"
out=$(run 'cat /var/qing/wifi.key; cat /proc/1/environ | wc -c; head -c 8 /dev/mem | wc -c; echo done')
check "key 读不到；别的进程的环境变量、/dev/mem 读不到" test "$(echo "$out" | tr '\n' ' ')" = "0 0 done "
out=$(run 'echo x > /var/qing/plain.txt; rm /var/qing/plain.txt; chmod 777 /var/qing/plain.txt; echo y > /var/qing/new; echo 1 > /proc/sys/kernel/sysrq; kill -STOP 1; cat /var/qing/plain.txt; echo ok > $TMPDIR/t && cat $TMPDIR/t')
check "写不了、删不了、改不了权限、发不了信号；临时目录能写" test "$(echo "$out" | tr '\n' ' ')" = "plain-file ok "
out=$(run "echo $KEY")
check "输出里的 key 遮掉了" test "$out" = "（遮掉了）"
curl -s -m 20 -H "X-Qing-Code: $CODE" "$CON/api/syslog?format=text&n=0" > "$W/syslog.txt"; cp "$W/syslog.txt" "$OUT/qdb-syslog.txt"
check "守门人记了是 agent:qdb 做的" grep -q '\[guard\] qdb.run.*agent:qdb' "$W/syslog.txt"
check "命令的原文记了" grep -q '\[qdb.run\] id -u' "$W/syslog.txt"
check "日志里没有 key" sh -c '! grep -q "$1" "$2"' _ "$KEY" "$W/syslog.txt"
check "人从手机端的口子调不到 qdb.run" sh -c 'curl -s -m 20 -X POST -H "X-Qing-Code: $1" -d "{\"tool\":\"qdb.run\",\"args\":{\"command\":\"id\"}}" "$2/api/call" | grep -q "\"ok\":false"' _ "$CODE" "$CON"
halt

echo "== 二、不开开发者模式：没有入口"
state
check "开机" boot ""
check "/mcp 是 404" test "$(rpc tools/list '{}')" = 404
halt

echo "== 三、内核没有 Landlock：qdb.run 不跑"
state
check "开机（开发者模式，lsm=lockdown）" boot "QING_DEV=1 QING_APPEND=lsm=lockdown"
out=$(run 'echo ran > $TMPDIR/ran; echo ran')
check "报内核没有 Landlock，命令没跑" sh -c 'echo "$1" | grep -q "Landlock" && ! echo "$1" | grep -q "^ran"' _ "$out"
halt

if [ -z "$fail" ]; then echo "== 调试工具在 $ARCH 的 QEMU 里验过了"; else echo "== 有一步没过，看 $OUT/qdb-*.log"; exit 1; fi
