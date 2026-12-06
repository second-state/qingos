#!/usr/bin/env bash
# 在 UNO Q 出厂的 Linux 上跑：把擎的内核和 initramfs 放进 ESP，加一条启动项。
# 不动出厂系统的任何东西——它那条启动项还在，开机菜单里多一个“擎 qing”，选错了重启就回去。
#
#   把 image/out/unoq/ 里的 Image、initramfs.cpio.gz、qrb2210-arduino-imola.dtb 和这个脚本一起拷到板子上，
#   然后：sudo bash install.sh [--default]
#
#   --default   以后开机默认进擎（出厂系统在菜单里还能选）。回出厂系统：擎的串口 /factory，或者设置 → 系统「回出厂系统」
#   --try       只进一次擎，下次开机自己回出厂系统（没有串口线时用）。靠 systemd-boot 的试次数：
#               启动项叫 qing-a+1.conf、排在最前，试过一次就沉到最后；擎不记成功（qing.trial）。
#               loader.conf 里出厂的 default 那行先注释掉，备份在 loader.conf.qing-bak。
#   --check     不装擎，只验 --try 靠的那套：复制一条出厂启动项，带 +1 计数、排在最前，重启后看它改没改名
#   --remove    拆掉：删启动项和文件，loader.conf 还原
#   --back      /factory 之后回擎：只把默认改回擎，不拷文件。板子在线升级过就用它，不用 --default（那会装回这里的旧文件）
#   --dev       再加这一个：打开开发者模式（串口 /sh 进 shell，docs/adr/0010）。可以和上面的一起用，比如 --try --dev。
#               关掉在擎的设置 → 系统里，或者删 $STATE/dev-mode。

set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ESP=${ESP:-/boot/efi}
# 擎的状态盘借的是出厂系统 home 分区里的这个目录（启动项里的 qing.state=home:qing-state）。
STATE=${STATE:-/home/arduino/qing-state}
# --dev 能放在任何位置；剩下的第一个参数是装法。
DEV=
ARGS=()
for a in "$@"; do
  if [ "$a" = --dev ]; then DEV=1; else ARGS+=("$a"); fi
done
set -- "${ARGS[@]+"${ARGS[@]}"}"
# 两个槽：a、b。第一次装进 a；以后的升级由擎自己写进另一个槽（控制台「升级」），起不来三次自动退回。
SLOT=${SLOT:-a}
# 用哪份设备树：默认带微雪屏的（第一台设备就是带屏的）；没接屏用 DTB=qrb2210-arduino-imola.dtb
DTB=${DTB:-qrb2210-arduino-imola-screen.dtb}
# 多加的启动参数（排查用，比如 initcall_blacklist=...）
EXTRA=${EXTRA:-}
DST=$ESP/qing/$SLOT
ENTRY=$ESP/loader/entries/qing-$SLOT.conf

[ "$(id -u)" = 0 ] || { echo "要 sudo" >&2; exit 1; }
[ -d "$ESP/loader/entries" ] || { echo "$ESP 下没有 loader/entries：这不是 systemd-boot 的 ESP？看 README" >&2; exit 1; }

# 出厂的 default 那行注释掉，不然它总是赢；原样留一份，拆的时候还原。
park_default() {
  [ -f "$ESP/loader/loader.conf.qing-bak" ] || cp "$ESP/loader/loader.conf" "$ESP/loader/loader.conf.qing-bak"
  sed -i 's/^default /#default /' "$ESP/loader/loader.conf"
}

if [ "${1:-}" = --check ]; then
  # 最新的那条出厂启动项（版本号最大的）。
  src=$(ls "$ESP"/loader/entries/*.conf | grep -v '/qing-' | sort -V | tail -1)
  [ -n "$src" ] || { echo "没找到出厂启动项" >&2; exit 1; }
  rm -f "$ESP"/loader/entries/qing-check*.conf
  { echo "sort-key   0check"; grep -v -e '^sort-key' -e '^title' "$src"; echo "title      试次数检查（还是出厂系统）"; } > "$ESP/loader/entries/qing-check+1.conf"
  park_default
  echo "装了 qing-check+1.conf（还是出厂系统）。重启后看 ls $ESP/loader/entries：变成 qing-check+0-1.conf 就说明计数能用。"
  exit 0
fi

if [ "${1:-}" = --remove ]; then
  rm -rf "$ESP/qing" "$ESP"/loader/entries/qing-*.conf
  sed -i '/^default qing-/d' "$ESP/loader/loader.conf" 2>/dev/null || true
  [ -f "$ESP/loader/loader.conf.qing-bak" ] && mv "$ESP/loader/loader.conf.qing-bak" "$ESP/loader/loader.conf"
  echo "拆掉了。"
  exit 0
fi

# 从出厂系统回擎（/factory 之后），不装文件：槽里已经是在线升级装上的版本，再装一遍会把它换成这里的旧文件（2026-10-23 踩过）。
if [ "${1:-}" = --back ]; then
  ls "$ESP"/loader/entries/qing-*.conf >/dev/null 2>&1 || { echo "没有擎的启动项，先装" >&2; exit 1; }
  sed -i '/^default /d' "$ESP/loader/loader.conf"
  echo "default qing-*" >> "$ESP/loader/loader.conf"
  echo "下次开机默认进擎（版本最高的槽）。"
  exit 0
fi

for f in Image initramfs.cpio.gz qrb2210-arduino-imola.dtb "$DTB"; do
  [ -f "$HERE/$f" ] || { echo "缺 $HERE/$f" >&2; exit 1; }
done

mkdir -p "$DST"
cp "$HERE/Image" "$HERE/initramfs.cpio.gz" "$HERE/qrb2210-arduino-imola.dtb" "$DST/"
# 退路设备树（USB 硬写成主机）和带屏的设备树也放过去，启动项里 devicetree 换一行就能切
for f in qrb2210-arduino-imola-host.dtb qrb2210-arduino-imola-screen.dtb qrb2210-arduino-imola-gadget.dtb; do
  [ -f "$HERE/$f" ] && cp "$HERE/$f" "$DST/"
done

# 数据盘（字体）：没有状态盘时放在启动分区上，init 从这里挂。两个槽共用一份。
# 有 qing-data-device.squashfs 就用它（只有字体）；qing-data.squashfs 还带着 QEMU 验收用的测试文件。
if [ -f "$HERE/qing-data-device.squashfs" ]; then
  cp "$HERE/qing-data-device.squashfs" "$ESP/qing/qing-data.squashfs"
elif [ -f "$HERE/qing-data.squashfs" ]; then
  cp "$HERE/qing-data.squashfs" "$ESP/qing/"
fi

# 开发盘（静态的 Toybox、mksh、strace）：放进状态盘，开发者模式开着时 init 才挂。屏上打开开发者模式也要它在。
if [ -f "$HERE/qing-dev.squashfs" ]; then
  mkdir -p "$STATE"
  cp "$HERE/qing-dev.squashfs" "$STATE/"
fi
if [ -n "$DEV" ]; then
  mkdir -p "$STATE"
  echo "install.sh --dev" > "$STATE/dev-mode"
  echo "开发者模式打开了：擎的串口上 /sh 进 shell。"
fi

# clk_ignore_unused pd_ignore_unused：固件占着一些时钟和电源域，内核数不清，别关。
# console=ttyMSM0：JCTL 排针上的调试串口（1.8 V！），115200。
rm -f "$ESP"/loader/entries/qing-$SLOT*.conf
# 排序：擎的启动项都带 sort-key 和往上数的 version，loader.conf 写 default qing-*。systemd-boot 把三次用完的排到最后，
# 再按 version 从新到旧排，取最前的那条：升级的新槽起不来就退回老槽（crates/qconsole/src/ota.rs 开头）。
LAST=$(cat "$ESP"/loader/entries/qing-*.conf 2>/dev/null | sed -n 's/^version *\([0-9][0-9]*\).*/\1/p' | sort -n | tail -1 || true)
VERSION=$(( ${LAST:-0} + 1 ))
TRIAL=
SORT="sort-key   qing"
if [ "${1:-}" = --try ]; then
  rm -f "$ESP"/loader/entries/qing-check*.conf
  ENTRY=$ESP/loader/entries/qing-$SLOT+1.conf
  TRIAL=" qing.trial"
  SORT="sort-key   0qing"
  park_default
fi
cat > "$ENTRY" <<EOF
${SORT}
version    $VERSION
title      擎 qing（${SLOT}）
linux      /qing/$SLOT/Image
initrd     /qing/$SLOT/initramfs.cpio.gz
devicetree /qing/$SLOT/$DTB
options    console=ttyMSM0,115200 clk_ignore_unused pd_ignore_unused deferred_probe_timeout=30 init=/init quiet loglevel=4 panic=10 qing.slot=$SLOT firmware_class.path=/var/qing/firmware mac80211_hwsim.radios=0 qing.state=home:qing-state${TRIAL}${EXTRA:+ $EXTRA}
EOF

if [ "${1:-}" = --try ]; then
  echo "装好了，只试一次：重启进擎，再重启（或断电再上电）回出厂系统。"
elif [ "${1:-}" = --default ]; then
  touch "$ESP/loader/loader.conf"
  sed -i '/^default /d' "$ESP/loader/loader.conf"
  echo "default qing-*" >> "$ESP/loader/loader.conf"
  echo "装好了，以后默认进擎。"
else
  echo "装好了。重启，串口上的启动菜单里选“擎 qing（${SLOT}）”；稳了再 --default。"
fi
command -v bootctl >/dev/null && bootctl list 2>/dev/null | sed -n '1,40p' || true
