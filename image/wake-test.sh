#!/usr/bin/env bash
# 唤醒词（ADR 0071），在 QEMU 里验。产品配置 wake 写了 [audio.wake]，词是测试录音 wake.wav 里说的。要对上：
#   镜像的数据盘带了模型，音频进程载好了它；
#   没人按键，录音放到那个词，音频进程认到，运行时收到 Wake("唤醒词")，接着录下后面的话；
#   按 C 静音以后再放一遍（重开机），不认。
#
#   PRODUCT=wake ARCH=arm64 image/docker/build.sh   # 先出参考机型 desk 加产品配置 wake 的镜像
#   image/wake-test.sh                              # 约三分钟
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
OUT=image/out/unoq
grep -q '^\[audio.wake\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "image/out/unoq 不是带唤醒词的镜像：先 PRODUCT=wake ARCH=arm64 image/docker/build.sh"; exit 1; }
LOG=$OUT/wake.log
STATE=$OUT/wake-state.img
FIFO=$OUT/wake.fifo
fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() {  # 等「$1」出现，最多 $2 秒
  for _ in $(seq "$2"); do clean | grep -qF -- "$1" && return 0; sleep 1; done
  return 1
}
# 开一次机。$1 是开机后先按的键（空着不按）。
boot() {
  rm -f "$STATE"; truncate -s 64M "$STATE"; mkfs.ext4 -q -F -L qing-state "$STATE"
  rm -f "$FIFO" "$LOG"; mkfifo "$FIFO"
  ( QING_TOUCH=0 QING_STATE=$STATE QING_MIC=/usr/share/qing/test/wake.wav ARCH=arm64 image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  check "音频进程就绪" wait_for "[audio] ready" 400
  if [ -n "$1" ]; then
    wait_for "light on after" 60
    printf '%s\n' "$1" >&3
    check "静音了" wait_for "mute switch on" 30
  fi
  check "唤醒词的模型载好了" wait_for "loaded the model for wake word \"文森特卡索\"" 120
}
halt() { printf '/quit\n' >&3; wait_for "Power down" 60; kill $Q 2>/dev/null; exec 3>&-; }
trap 'kill $Q 2>/dev/null; exec 3>&-; rm -f "$FIFO" "$STATE"' EXIT

echo "== 不按键，录音里说了唤醒词"
boot ""
check "音频进程认到了" wait_for "[audio] heard the wake word \"文森特卡索\"" 120
check "运行时收到 Wake(唤醒词)" wait_for "woken by the wake word" 10
check "接着录下了后面的话" wait_for "[audio] recorded" 60
halt

echo "== 按 C 静音，再放一遍"
boot "/c"
check "录音放完了" wait_for "[audio] the file that stands in for the microphone ended" 120
check "静音时不认" bash -c "! sed 's/\x1b\[[0-9;]*m//g' '$LOG' | grep -qF 'heard the wake word'"
halt

[ -z "$fail" ] && echo "== 全部通过" || { echo "== 有失败，看 $LOG"; exit 1; }
