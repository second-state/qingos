#!/usr/bin/env bash
# 语音开机验收：数据盘上的测试录音当麦克风，看它能不能听、想、问、说。
# 虚拟机慢（没有 KVM 时模型要加载一两分钟），所以不按秒喂，而是盯着串口等关键句子再按键。
#
#   image/voice-test.sh            # 失败退出码非零；串口记录在 image/out/voice.log，它说的话在 image/out/said.wav

set -uo pipefail
cd "$(dirname "$0")/.."
# 板子的镜像也能验（ARCH=arm64：qemu-system-aarch64 virt，没有 KVM 会很慢，TIMEOUT 给足）。
OUT=image/out; [ "${ARCH:-}" = arm64 ] && OUT=image/out/unoq
LOG=$OUT/voice.log
SAID=$OUT/said.wav
[ -f "$OUT/qing-data.squashfs" ] || { echo "没有数据盘（image/sherpa/models.sh 再 image/build.sh）" >&2; exit 2; }
rm -f "$SAID" "$LOG"

# 状态盘和启动分区替身都用新的，别碰真正的账本，也别让旧的常设权限把“允许吗”那一步跳过去。
export QING_STATE=$OUT/voice-state.img
rm -f "$QING_STATE"; truncate -s 32M "$QING_STATE"; mkfs.ext4 -q -F -L qing-state "$QING_STATE"
if [ -f "$OUT/qing-esp.img" ]; then export QING_ESP=$OUT/voice-esp.img; cp "$OUT/qing-esp.img" "$QING_ESP"; fi

FIFO=$(mktemp -u)
mkfifo "$FIFO"
# 让 FIFO 一直开着，不然 QEMU 读到 EOF 就把 stdin 关了。
exec 3<>"$FIFO"
QING_SAID=$SAID QING_MIC=/usr/share/qing/test/mic.wav MEM=${MEM:-3G} timeout "${TIMEOUT:-900}" image/run.sh < "$FIFO" > "$LOG" 2>&1 &
QEMU=$!
trap 'kill $QEMU 2>/dev/null; rm -f "$FIFO"' EXIT

send() { printf '%s\n' "$1" >&3; }
# 等某句话出现在串口上。
wait_for() {
  local deadline=$((SECONDS + ${2:-300}))
  while [ $SECONDS -lt $deadline ]; do
    if grep -qF -- "$1" "$LOG" 2>/dev/null; then return 0; fi
    kill -0 $QEMU 2>/dev/null || return 1
    sleep 1
  done
  return 1
}
# 全模拟的 aarch64（没有 KVM）比 x86 的 TCG 还慢，每一步的时限按 SLOW 倍放大。
SLOW=${SLOW:-1}; [ "${ARCH:-}" = arm64 ] && SLOW=${SLOW_ARM64:-4}
step() { if wait_for "$1" "$(( ${2:-300} * SLOW ))"; then echo "  ok   $1 ($SECONDS s)"; else echo "  FAIL $1 ($SECONDS s)"; fail=1; fi; }
fail=0

echo "== 开机、联网、感官就绪"
step "秒亮灯" 120
step "[sense] 就绪：麦克风 file，音箱 alsa" 400
echo "== 听"
step "听到：你好小擎" 200
step "你> 把灯调到30%" 300
step "灯 → 30%" 60
step "你> 明天去北京的航班" 300
echo "== 问（念出来）"
step "允许吗" 200
step "[sense] 放完" 400
send "/b"
echo "== 答（念出来）"
step "最早一班" 200
wait_for "[sense] 放完" 1 >/dev/null; sleep 1
# 第二次“放完”
deadline=$((SECONDS + 400)); until [ "$(grep -c '\[sense\] 放完' "$LOG")" -ge 2 ] || [ $SECONDS -ge $deadline ]; do sleep 2; done
[ "$(grep -c '\[sense\] 放完' "$LOG")" -ge 2 ] && echo "  ok   答案放完了 ($SECONDS s)" || { echo "  FAIL 答案没放完"; fail=1; }
send "/quit"
step "Power down" 60

if [ -s "$SAID" ] && [ "$(stat -c %s "$SAID")" -gt 100000 ]; then
  echo "  ok   它说的话录下来了：$SAID（$(stat -c %s "$SAID") 字节）"
else
  echo "  FAIL $SAID 是空的"; fail=1
fi
[ "$fail" = 0 ] && echo "== 全部通过" || echo "== 有失败，看 $LOG"
exit $fail
