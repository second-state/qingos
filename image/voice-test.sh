#!/usr/bin/env bash
# 语音开机验收：数据盘上的测试录音当麦克风，看感官进程能不能起来、听到名字、切出几句话。
# 识别和合成不在镜像里（docs/adr/0004），所以这里只验到"录音交给了运行时"。
# 虚拟机慢（没有 KVM 时模型要加载一两分钟），所以不按秒喂，而是盯着串口等关键句子。
#
#   image/voice-test.sh            # 失败退出码非零；串口记录在 image/out/voice.log

set -uo pipefail
cd "$(dirname "$0")/.."
# 板子的镜像也能验（ARCH=arm64：qemu-system-aarch64 virt，没有 KVM 会很慢，TIMEOUT 给足）。
OUT=image/out; [ "${ARCH:-}" = arm64 ] && OUT=image/out/unoq
LOG=$OUT/voice.log
[ -f "$OUT/qing-data.squashfs" ] || { echo "没有数据盘（image/sherpa/models.sh 再 image/build.sh）" >&2; exit 2; }
rm -f "$LOG"

# 状态盘和启动分区替身都用新的，别碰真正的账本，也别让旧的常设权限把“允许吗”那一步跳过去。
export QING_STATE=$OUT/voice-state.img
rm -f "$QING_STATE"; truncate -s 32M "$QING_STATE"; mkfs.ext4 -q -F -L qing-state "$QING_STATE"
if [ -f "$OUT/qing-esp.img" ]; then export QING_ESP=$OUT/voice-esp.img; cp "$OUT/qing-esp.img" "$QING_ESP"; fi

FIFO=$(mktemp -u)
mkfifo "$FIFO"
# 让 FIFO 一直开着，不然 QEMU 读到 EOF 就把 stdin 关了。
exec 3<>"$FIFO"
QING_MIC=/usr/share/qing/test/mic.wav MEM=${MEM:-2G} timeout "${TIMEOUT:-900}" image/run.sh < "$FIFO" > "$LOG" 2>&1 &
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
echo "== 听：名字，然后两句话的录音"
step "听到：你好小擎" 200
step "[sense] 录了" 300
# 测试录音里有两句话。
deadline=$((SECONDS + 300 * SLOW)); until [ "$(grep -c '\[sense\] 录了' "$LOG")" -ge 2 ] || [ $SECONDS -ge $deadline ]; do sleep 2; done
[ "$(grep -c '\[sense\] 录了' "$LOG")" -ge 2 ] && echo "  ok   两句话都录下来了 ($SECONDS s)" || { echo "  FAIL 第二句没录到"; fail=1; }
send "/quit"
step "Power down" 60
[ "$fail" = 0 ] && echo "== 全部通过" || echo "== 有失败，看 $LOG"
exit $fail
