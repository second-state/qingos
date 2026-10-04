#!/usr/bin/env bash
# 开机验收：在 QEMU 里开机，串口上走一遍四件事，检查输出。
#
#   image/smoke.sh            # 跑并检查，失败退出码非零
#   KEEP=1 image/smoke.sh     # 把串口记录留在 image/out/boot.log
#
# 没有 KVM 也能跑（TCG 慢一点，开机大约 10 秒）。

set -uo pipefail
cd "$(dirname "$0")/.."
OUT=image/out
LOG=$OUT/boot.log

[ -f "$OUT/vmlinuz" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 image/build.sh" >&2; exit 2; }

# 宿主机上起一个小 HTTP 服务，虚拟机里通过 10.0.2.2 取它：证明 DHCP、路由、TCP、HTTP 全通。
WWW=$(mktemp -d)
TOKEN="hello-from-host-$$-$(date +%s)"
echo "$TOKEN" > "$WWW/hello.txt"
( cd "$WWW" && exec python3 -m http.server 8765 --bind 127.0.0.1 >/dev/null 2>&1 ) &
HTTP_PID=$!
trap 'kill $HTTP_PID $MCU_PID 2>/dev/null; rm -rf "$WWW"' EXIT
sleep 1

# 模拟 MCU：连到 QEMU 第二个串口的 socket。两次确认都从它那头按键，不走终端的 /a /b；
# 最后拨一下静音开关、报一次“有人走近”。
cargo build --quiet --bin qing-mcu-sim
MCU_SIM=target/debug/qing-mcu-sim
MCU_LOG=$OUT/mcu.log
rm -f "$OUT/mcu.sock"
mcu() {
  # 等 QEMU 把 socket 建出来
  for _ in $(seq 100); do [ -S "$OUT/mcu.sock" ] && break; sleep 0.2; done
  "$MCU_SIM" --socket "$OUT/mcu.sock" --script \
    "wait idle;wait needsyou;press B;wait idle;wait needsyou;sleep 3000;press A;wait idle;mute 1;sleep 800;mute 0;sleep 500;dist 42;sleep 500;dist 300;sleep 60000" \
    2> "$MCU_LOG"
}
mcu &
MCU_PID=$!

# 等开机，然后一句一句喂进串口。
feed() {
  sleep "${BOOT_WAIT:-25}"
  printf '/net\n';              sleep 1
  printf '/resolve github.com\n'; sleep 3
  printf '/fetch http://10.0.2.2:8765/hello.txt\n'; sleep 4
  if [ -n "${SMOKE_TLS:-}" ]; then
    printf '/fetch https://api.github.com/zen\n'; sleep 8
  fi
  printf '/ps\n';               sleep 2
  printf '把灯调到 30%%\n';      sleep 3
  printf '明天去北京的航班\n';     sleep 5      # MCU 那头按 B
  printf '点一份咖啡外卖\n';      sleep 2
  printf '好\n';                sleep 4      # MCU 那头按 A
  printf '撤销\n';              sleep 2
  printf '你刚才做了什么\n';      sleep 4      # 这段时间 MCU 拨静音、报距离
  printf '/quit\n';             sleep 6
}

feed | timeout "${TIMEOUT:-180}" image/run.sh 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | tr -d '\r' > "$LOG"

fail=0
expect() {
  if grep -qF -- "$1" "$LOG"; then
    echo "  ok   $1"
  else
    echo "  FAIL $1"; fail=1
  fi
}

echo "== 开机"
expect "[init] qing-init · PID 1"
expect "秒亮灯"
echo "== 网络（纯 Rust：DHCP、DNS、HTTP）"
expect "联网：eth0 10.0.2.15/24 网关 10.0.2.2 DNS 10.0.2.3"
expect "github.com → "
expect "$TOKEN"
if [ -n "${SMOKE_TLS:-}" ]; then
  expect "https://api.github.com/zen → 200 OK"
fi
echo "== 整台机器只有我们的进程"
expect "/init"
expect "/bin/qing --config /etc/qing.toml"
expect "/bin/qing-cap light"
expect "/bin/qing-cap order"
expect "/qing/light"            # cgroup
echo "== 桥：MCU 在第二个串口上"
expect "桥：/dev/ttyS1，115200 波特"
expect "MCU 在线 v1，8 颗灯，3 个键"
expect "静音开关 开"
expect "有人走近"
if grep -q "等到了 ring=needsyou" "$MCU_LOG" && grep -q "按了 A" "$MCU_LOG"; then
  echo "  ok   MCU 看到了灯环状态、按了键"
else
  echo "  FAIL MCU 那头没对上（看 $MCU_LOG）"; fail=1
fi
echo "== 四件事（两次确认都是 MCU 按的键）"
expect "灯 → 30%"
expect "闪"
expect "允许吗？按确认键是这一次"
expect "最早一班C A 一三零二"
expect "确认吗？按确认键"
expect "这个得按键才算"
expect "下单了，咖啡"
expect "撤不了，已经发出去了"
expect "你按键确认的"
echo "== 关机"
expect "运行时说关机"
expect "Power down"

if [ "$fail" = 0 ]; then
  echo "== 全部通过"
  [ -n "${KEEP:-}" ] || rm -f "$LOG" "$MCU_LOG"
else
  echo "== 有失败，串口记录在 $LOG" >&2
fi
exit $fail
