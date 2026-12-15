#!/usr/bin/env bash
# 探本网段（ADR 0064），在 QEMU 里验。要对上：
#   probe（crates/probe-test）装在状态盘上，开发者模式开机（后装的只有开发者模式下认 lan_probe）；日志说它能探本网段；
#   本网段是 QEMU 用户态网络的 10.0.2.15/24；Mac 上起的假服务虚拟机里在 10.0.2.2：
#   tcp_probe 探出开着的端口是 open、没开的不是 open；tcp_exchange 读到 banner、发 ping 收回 ping；udp_exchange 收回 hi；
#   ARP 表里有 10.0.2.2；网段外的地址（192.168.1.1）、公网地址（8.8.8.8）整个请求拿到错；
#   日志写了探了几个目标，不写收发的内容。
#   测速（ADR 0078）：Mac 上起测速服务（协议照 VibeScope 的 wifi_test_server.py），lan_speed 下行、上行收到字节，
#   延迟 40 个包都回了；端口小于 1024 的拿到错。
#
#   ARCH=arm64 image/docker/build.sh    # 先出参考机型 desk 的镜像
#   image/probe-test.sh                 # 约两分钟
# 和 qingos-sdk 一起改、qapp 还没发布时：先自己编好 probe_test.wasm，PROBE_WASM=<路径> 给它，脚本不再编。
# 用真的测速服务：SPEED_SERVER=<wifi_test_server.py 的路径>。不给就用下面一样协议的小服务。
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
[ -f "$OUT/Image" ] || { echo "先 ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/probe.log
STATE=$OUT/probe-state.img
FIFO=$OUT/probe.fifo

echo "== 编 probe（wasm，再编成 arm64 的本机码）"
WASM=${PROBE_WASM:-target/wasm32-unknown-unknown/release/probe_test.wasm}
[ -n "${PROBE_WASM:-}" ] || cargo build --release --quiet --target wasm32-unknown-unknown -p probe-test || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/probe/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/probe-test/app.toml "$STATE_DIR/apps/probe/"
target/release/qwasm-compile "$WASM" "$STATE_DIR/apps/probe/.native/probe.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

echo "== Mac 上起假服务：TCP 给 banner 再回一遍收到的，UDP 原样回"
PORTS=$(python3 -I -c 'import socket
s=[socket.socket() for _ in range(3)]
[x.bind(("127.0.0.1",0)) for x in s]
print(" ".join(str(x.getsockname()[1]) for x in s))')
read -r OPEN UDP CLOSED <<<"$PORTS"
PORTS=$(python3 -I -c 'import socket
s=[socket.socket() for _ in range(2)]
[x.bind(("127.0.0.1",0)) for x in s]
print(" ".join(str(x.getsockname()[1]) for x in s))')
read -r SPEED_TCP SPEED_UDP <<<"$PORTS"
if [ -n "${SPEED_SERVER:-}" ]; then
  python3 -I "$SPEED_SERVER" --tcp "$SPEED_TCP" --udp "$SPEED_UDP" --bind 127.0.0.1 >/dev/null & SPEED=$!
else
  python3 -I - "$SPEED_TCP" "$SPEED_UDP" <<'PY' & SPEED=$!
import socket, sys, threading, time
t = socket.socket(); t.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); t.bind(("127.0.0.1", int(sys.argv[1]))); t.listen(4)
d = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); d.bind(("127.0.0.1", int(sys.argv[2])))
def udp():
    while True:
        b, a = d.recvfrom(2048); d.sendto(b, a)
def one(c):
    line = b""
    while not line.endswith(b"\n"):
        b = c.recv(1)
        if not b: return c.close()
        line += b
    cmd, n = line.split()[:2]; n = min(max(float(n), 1.0), 30.0)
    if cmd == b"DOWN":
        end = time.monotonic() + n
        while time.monotonic() < end: c.sendall(b"\0" * 65536)
    else:
        total, t0, tl = 0, None, None
        while True:
            b = c.recv(65536)
            if not b: break
            now = time.monotonic(); t0 = t0 or now; tl = now; total += len(b)
        c.sendall(f"RESULT {total} {int((tl - t0) * 1000) if t0 else 0}\n".encode())
    c.close()
threading.Thread(target=udp, daemon=True).start()
while True:
    c, _ = t.accept(); threading.Thread(target=one, args=(c,), daemon=True).start()
PY
fi
python3 -I - "$OPEN" "$UDP" <<'PY' & FAKE=$!
import socket, sys, threading
o, u = int(sys.argv[1]), int(sys.argv[2])
t = socket.socket(); t.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); t.bind(("127.0.0.1", o)); t.listen(16)
d = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); d.bind(("127.0.0.1", u))
def udp():
    while True:
        b, a = d.recvfrom(2048); d.sendto(b, a)
def one(c):
    try:
        c.sendall(b"SSH-2.0-fake-box\r\n"); b = c.recv(64)
        if b: c.sendall(b)
    finally:
        c.close()
threading.Thread(target=udp, daemon=True).start()
while True:
    c, _ = t.accept(); threading.Thread(target=one, args=(c,), daemon=True).start()
PY

rm -f "$FIFO"; mkfifo "$FIFO"
( QING_TOUCH=0 QING_STATE=$STATE QING_DEV=1 ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q $FAKE $SPEED 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -q -- "$1" && return 0; sleep 1; done
  return 1
}
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
call() { curl -s -H "X-Qing-Code: $code" -X POST -d "$1" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/call"; }
# 回复里找第一个叫 $1 的字段，按 JSON 打出来。
pick() { python3 -I -c 'import json,sys
def f(v,k):
    if isinstance(v,dict):
        if k in v: return v[k]
        vs=v.values()
    elif isinstance(v,list): vs=v
    else: return None
    for x in vs:
        r=f(x,k)
        if r is not None: return r
try: print(json.dumps(f(json.load(sys.stdin),sys.argv[1]),ensure_ascii=False))
except Exception: print("null")' "$1"; }
# 事件里某个 tag 的那一条。
event() { call '{"tool":"probe.results"}' | python3 -I -c 'import json,sys
def f(v):
    if isinstance(v,list) and v and isinstance(v[0],dict) and "tag" in v[0]: return v
    for x in (v.values() if isinstance(v,dict) else v if isinstance(v,list) else []):
        r=f(x)
        if r: return r
evs=[e for e in (f(json.load(sys.stdin)) or []) if e.get("tag")==sys.argv[1]]
print(json.dumps(evs[-1] if evs else None))' "$1"; }

check "开机" wait_for "type a sentence" 150
code=$(clean | grep -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "日志说 probe 能探本网段" wait_for "\[probe\] probe can probe the local network" 5
G=10.0.2.2
r=$(call "{\"tool\":\"probe.start\",\"args\":{\"ports\":[\"$G:$OPEN\",\"$G:$CLOSED\"],\"banner\":\"$G:$OPEN\",\"udp\":[\"$G:$UDP\"]}}")
check "三个请求都给了编号（$(echo "$r" | pick ids)）" test "$(echo "$r" | pick ids | python3 -I -c 'import json,sys; v=json.load(sys.stdin); print(bool(v) and all(i>0 for i in v))')" = True
check "本网段是 10.0.2.15/24" test "$(echo "$r" | pick net | python3 -I -c 'import json,sys; v=json.load(sys.stdin) or {}; print(v.get("ip"), v.get("prefix"))')" = "10.0.2.15 24"
check "日志写了探了几个目标" wait_for "\[probe\] probe tcp_probe 2 targets" 5
sleep 4
ports=$(event ports)
check "开着的端口是 open（${ports}）" test "$(echo "$ports" | python3 -I -c 'import json,sys; v=json.load(sys.stdin); print(v["ok"]["results"][0]["state"])' 2>/dev/null)" = open
check "没开的端口不是 open" test "$(echo "$ports" | python3 -I -c 'import json,sys; v=json.load(sys.stdin); print(v["ok"]["results"][1]["state"])' 2>/dev/null)" != open
banner=$(event banner | python3 -I -c 'import json,sys,base64; v=json.load(sys.stdin); print("|".join(base64.b64decode(r).decode() .strip() for r in v["ok"]["reads_b64"]))' 2>/dev/null)
check "读到 banner，发 ping 收回 ping（${banner}）" test "$banner" = "SSH-2.0-fake-box|ping"
udp=$(event udp | python3 -I -c 'import json,sys,base64; v=json.load(sys.stdin); print(base64.b64decode(v["ok"]["replies"][0]["data_b64"]).decode())' 2>/dev/null)
check "UDP 收回 hi（${udp}）" test "$udp" = hi
r=$(call '{"tool":"probe.start","args":{"ports":[],"banner":"","udp":[]}}')
check "ARP 表里有东西（$(echo "$r" | pick arp)）" test "$(echo "$r" | pick arp)" -gt 0
call '{"tool":"probe.start","args":{"ports":["192.168.1.1:80"],"banner":"8.8.8.8:53","udp":[]}}' >/dev/null
sleep 2
check "网段外的地址拿到错" test "$(event ports | python3 -I -c 'import json,sys; print("error" in json.load(sys.stdin))')" = True
check "公网地址拿到错" test "$(event banner | python3 -I -c 'import json,sys; print("error" in json.load(sys.stdin))')" = True
! clean | grep -q -- "fake-box"; check "收发的内容不进日志" test $? -eq 0
# 测速同一时刻只许一个：一种测完再测下一种。
speed() { call "{\"tool\":\"probe.speed\",\"args\":{\"to\":\"$1\",\"mode\":\"$2\",\"secs\":2}}" >/dev/null; sleep "$3"; event "$2"; }
down=$(speed "$G:$SPEED_TCP" down 5)
check "下行收到字节（${down}）" test "$(echo "$down" | python3 -I -c 'import json,sys; v=json.load(sys.stdin)["ok"]; print(v["bytes"]>65536 and 1000<=v["ms"]<=4000)' 2>/dev/null)" = True
up=$(speed "$G:$SPEED_TCP" up 6)
check "上行测速服务收到字节（${up}）" test "$(echo "$up" | python3 -I -c 'import json,sys; v=json.load(sys.stdin)["ok"]; print(v["bytes"]>65536 and 1000<=v["ms"]<=4000)' 2>/dev/null)" = True
echo_=$(speed "$G:$SPEED_UDP" echo 3)
check "延迟 40 个包都回了（$(echo "$echo_" | head -c 160)…）" test "$(echo "$echo_" | python3 -I -c 'import json,sys; v=json.load(sys.stdin)["ok"]["rtt_ms"]; print(len(v)==40 and all(r is not None for r in v))' 2>/dev/null)" = True
check "日志写了测速" wait_for "\[probe\] probe lan_speed down $G:$SPEED_TCP 2 s" 2
low=$(speed "$G:80" down 1)
check "端口小于 1024 拿到错（${low}）" test "$(echo "$low" | python3 -I -c 'import json,sys; print("1024" in json.load(sys.stdin).get("error",""))' 2>/dev/null)" = True
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
if [ -z "$fail" ]; then echo "== 探本网段在 QEMU 里走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
