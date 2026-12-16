#!/usr/bin/env bash
# 看附近的 Wi‑Fi（ADR 0078），在 QEMU 里验。内核的模拟无线网卡两块，测试盘上的 hostapd 在 wlan1 当热点（qing-test，信道 1），
# 擎在 wlan0 上连它。开发者模式的 shell 给 wlan1 开 dhcpd，擎就拿到地址、不再重连；再给 eth0 配上 10.0.2.15，控制台才进得来。
# 要对上：
#   probe（crates/probe-test）的 probe.wifi 回了编号；wifi_link 说连着 qing-test、有 BSSID 和 2412 MHz、known 里有 qing-test；
#   wifi_survey 是一列；wifi_scan 的事件里有 qing-test，频率 2412，信息元素不是空的，里面有它的名字；
#   只要 5 GHz 时没有 qing-test；日志写了扫描，[probe] 的行里没有网络的名字。
#
#   ARCH=arm64 image/docker/build.sh    # 先出参考机型 desk 的镜像
#   image/wifi-scan-test.sh             # 约三分钟
# 和 qingos-sdk 一起改、qapp 还没发布时：先自己编好 probe_test.wasm，PROBE_WASM=<路径> 给它，脚本不再编。
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
[ -f "$OUT/Image" ] || { echo "先 ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/wifi-scan.log
STATE=$OUT/wifi-scan-state.img
FIFO=$OUT/wifi-scan.fifo

echo "== 编 probe（wasm，再编成 arm64 的本机码）"
WASM=${PROBE_WASM:-target/wasm32-unknown-unknown/release/probe_test.wasm}
[ -n "${PROBE_WASM:-}" ] || cargo build --release --quiet --target wasm32-unknown-unknown -p probe-test || exit 1
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile || exit 1
STATE_DIR=$(mktemp -d)
mkdir -p "$STATE_DIR/apps/probe/.native"
# 这里编的本机码放在设备放本机码的地方（.native/），当作设备自己编的：开机不清（ADR 0034 第 9 条）。
touch "$STATE_DIR/apps/.cwasm-scrubbed"
cp crates/probe-test/app.toml "$STATE_DIR/apps/probe/"
cp "$OUT/qing-dev.squashfs" "$STATE_DIR/"   # shell 要它
target/release/qwasm-compile "$WASM" "$STATE_DIR/apps/probe/.native/probe.cwasm" aarch64-unknown-linux-musl || exit 1
rm -f "$STATE"; truncate -s 256M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$STATE"; rm -rf "$STATE_DIR"

rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_STATE=$STATE QING_DEV=1 QING_WIFI=qing-test ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -a -q -- "$1" && return 0; sleep 1; done
  return 1
}
sh_do() { printf '/sh\n' >&3; sleep 2; for c in "$@"; do printf '%s\n' "$c" >&3; sleep 1; done; printf 'exit\n' >&3; sleep 2; }
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
call() { curl -s -m 20 -H "X-Qing-Code: $code" -X POST -d "$1" "http://127.0.0.1:${QING_CONSOLE_PORT:-8080}/api/call"; }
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
# 事件里某个 tag 的第 $2 条（从 1 数），没有是 null。
event() { call '{"tool":"probe.results"}' | python3 -I -c 'import json,sys
def f(v):
    if isinstance(v,list) and v and isinstance(v[0],dict) and "tag" in v[0]: return v
    for x in (v.values() if isinstance(v,dict) else v if isinstance(v,list) else []):
        r=f(x)
        if r: return r
evs=[e for e in (f(json.load(sys.stdin)) or []) if e.get("tag")==sys.argv[1]]
n=int(sys.argv[2])
print(json.dumps(evs[n-1] if len(evs)>=n else None, ensure_ascii=False))' "$1" "$2"; }
# 等第 $1 条 wifi 事件，最多 $2 秒。
wait_event() { for _ in $(seq "$2"); do e=$(event wifi "$1"); [ "$e" != null ] && { echo "$e"; return 0; }; sleep 1; done; echo null; }

check "开机" wait_for "type a sentence" 150
code=$(clean | grep -a -o 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
check "日志说 probe 能探本网段" wait_for "\[probe\] probe can probe the local network" 5
check "连上 qing-test（握手好了）" wait_for "handshake done" 120
# 两块网卡在同一台机器上：回包的源地址是本机 wlan1 的，内核默认当异常丢掉。照 image/wifi-reconnect-test.sh 放开。
sh_do "echo 1 > /proc/sys/net/ipv4/conf/wlan0/accept_local; echo 1 > /proc/sys/net/ipv4/conf/all/accept_local" \
      "ip addr add 192.168.77.1/24 dev wlan1" \
      "printf 'start 192.168.77.100\nend 192.168.77.150\ninterface wlan1\nlease_file /tmp/leases\npidfile /tmp/dhcpd.pid\noption subnet 255.255.255.0\noption lease 600\n' > /tmp/dhcpd.conf" \
      "touch /tmp/leases; dhcpd -f /tmp/dhcpd.conf &"
check "Wi‑Fi 上拿到地址（重连上了）" wait_for "\[net\] online again" 200
# 控制台从 eth0 进来（QEMU 的用户态网络把 Mac 的 8080 转到 10.0.2.15:80）。擎连的是 Wi‑Fi，eth0 没人配。
sh_do "ifconfig eth0 10.0.2.15 netmask 255.255.255.0 up"
sleep 2

r=$(call '{"tool":"probe.wifi","args":{"bands":[]}}')
link=$(echo "$r" | pick link)
check "probe.wifi 给了编号（$(echo "$r" | pick id)）" test "$(echo "$r" | pick id)" -gt 0 2>/dev/null
check "wifi_link 说连着 qing-test（${link}）" test "$(echo "$link" | python3 -I -c 'import json,sys; v=json.load(sys.stdin) or {}; print(v.get("ssid"), v.get("freq"), bool(v.get("bssid")), "qing-test" in (v.get("known") or []))')" = "qing-test 2412 True True"
check "wifi_link 有信号（$(echo "$link" | pick signal_dbm)）" test "$(echo "$link" | pick signal_dbm)" != null
check "wifi_survey 是一列（$(echo "$r" | pick survey | head -c 200)）" test "$(echo "$r" | pick survey | python3 -I -c 'import json,sys; print(isinstance(json.load(sys.stdin), list))')" = True
check "日志写了扫描" wait_for "\[probe\] probe wifi_scan all bands" 5
e=$(wait_event 1 30)
check "扫描的事件里有 qing-test，2412 MHz，信息元素里有它的名字（$(echo "$e" | head -c 300)）" test "$(echo "$e" | python3 -I -c 'import json,sys,base64
v=json.load(sys.stdin) or {}
b=[x for x in (v.get("ok") or {}).get("bss",[]) if x.get("ssid")=="qing-test"]
ok=bool(b) and b[0]["freq"]==2412 and b[0]["age_ms"] is not None and b"\x00\x09qing-test" in base64.b64decode(b[0]["ies_b64"])
print(ok)')" = True
call '{"tool":"probe.wifi","args":{"bands":["5"]}}' >/dev/null
e=$(wait_event 2 30)
check "只要 5 GHz 时没有 qing-test（$(echo "$e" | head -c 200)）" test "$(echo "$e" | python3 -I -c 'import json,sys
v=json.load(sys.stdin) or {}
print("ok" in v and not any(x.get("ssid")=="qing-test" for x in v["ok"]["bss"]))')" = True
! clean | grep -a "\[probe\]" | grep -q "qing-test"; check "[probe] 的行里没有网络的名字" test $? -eq 0
clean | grep -a -q "panicked" && { echo "  FAIL 运行时 panic 了"; fail=1; }
printf '/quit\n' >&3; sleep 2
clean | grep -a -E "\[probe\]|\[wifi\]|\[net\]" | head -20
if [ -z "$fail" ]; then echo "== 看附近的 Wi‑Fi 在 QEMU 里走通了"; else echo "== 有一项没过，看 $LOG"; exit 1; fi
