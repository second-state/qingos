#!/usr/bin/env bash
# Wi‑Fi 握手的验收：板子的镜像在 QEMU 里开机，内核的模拟无线网卡两块，测试盘上的 hostapd 在 wlan1 当热点
#（qing-test / WPA2‑PSK），擎在 wlan0 上扫描、关联、四次握手、装钥匙。看串口上有没有「握手好了」。
#
#   image/wifi-test.sh          # 要先 ARCH=arm64 image/docker/build.sh；约一分钟
set -uo pipefail
cd "$(dirname "$0")/.."
OUT=image/out/unoq
LOG=$OUT/wifi.log
FIFO=$OUT/wifi.fifo
rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
( QING_WIFI=qing-test ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
exec 3>"$FIFO"
ok=0
for i in $(seq 180); do
  if grep -q "握手好了" "$LOG" 2>/dev/null; then ok=1; break; fi
  if grep -qE "Wi‑Fi「.*」连不了|扫不到热点|MIC 对不上|连不上热点|握手帧|nl80211 说不行" "$LOG" 2>/dev/null; then break; fi
  sleep 1
done
sleep 2
printf '/quit\n' >&3; sleep 2; kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO"
sed 's/\x1b\[[0-9;]*m//g' "$LOG" | grep -aE "\[wifi\]|起了|hostapd|联网|wlan|Wi‑Fi" | head -20
if [ "$ok" = 1 ]; then echo "== Wi‑Fi 握手通了"; else echo "== 没通，看 $LOG"; exit 1; fi
