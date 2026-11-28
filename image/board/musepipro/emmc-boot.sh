#!/usr/bin/env bash
# 让码客龙 Long Mini 不靠 Mac 自己开 QingOS：往 eMMC 的启动分区加一个启动项（dragon 2026-11-24 同意）。
# 出厂系统（Bianbu）留着不动，Mac 经 adb 让它写文件。U-Boot 那边怎么选，看 emmc-boot.cmd。
#
#   emmc-boot.sh install <目录>   把目录里的 Image、initramfs.cpio.gz、k1-musepi-pro.dtb 放进 /boot/qing/a/（good 写 a），加钩子。装完还是开出厂系统
#                                 给别人装用 install.sh（产品发布的，从网上取签过名的版本，ADR 0059）；这个是开发时装自己编的
#   emmc-boot.sh qing             以后开机开 QingOS
#   emmc-boot.sh factory          以后开机开出厂系统
#   emmc-boot.sh status           现在是哪样
#   emmc-boot.sh remove           去掉钩子（换回备份的 env_k1-x.txt），删掉 /boot/qing/
#
# 写的东西只有两处：/boot/qing/（新目录）和 /boot/env_k1-x.txt（末尾加两行，原文件备份在旁边和 Mac 上）。
# QingOS 的状态放在 /boot/qing-log/（11-23 起就借这个目录）。
# 产品镜像里没有 Wi‑Fi 的名字和口令。要它自己连网，先照 image/out/usbboot-qing/mkcfg.py 把配置拼在 initramfs 后面：口令就存在 eMMC 上了。
#
# 开着 QingOS 时没有 adb。回出厂系统的办法，从轻到重：
#   1. 按住机身的返回键上电（emmc-boot.cmd 读 GPIO 72）。还没在真机上验过。
#   2. 烧录孔：断电，按住烧录孔上电，跑 usbboot.sh 开一次主线的 busybox，把 /boot/qing/mode 改成 0（image/out/usbboot-test/ 的 init 会挂这个分区）。
#   3. 烧录孔：进 U-Boot 的 fastboot，把备份的启动分区整个写回去（flash:bootfs，11-23 用过）。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${EMMC_BOOT_OUT:-$PWD/out/emmc-boot}
ENV=/boot/env_k1-x.txt
Q=/boot/qing
FILES="Image initramfs.cpio.gz k1-musepi-pro.dtb"

command -v adb >/dev/null || { echo "没有 adb：brew install android-platform-tools" >&2; exit 1; }
# 在出厂系统里跑一段 shell。adb 不带回退出码：在后面打一个标记，Mac 这边拆出来当返回值（和 devloop.sh 一样）。
dev() {
  local o
  o=$(adb exec-out "( $1
); echo QING_RC=\$?") || return 1
  [[ $o == *QING_RC=* ]] || { echo "adb 没跑完：$1" >&2; return 1; }
  printf '%s' "${o%QING_RC=*}"
  return "${o##*QING_RC=}"
}
need_device() {
  [ "$(adb devices | grep -c 'device$')" = 1 ] || { echo "adb 要看到正好一台设备：" >&2; adb devices >&2; exit 1; }
  adb root >/dev/null 2>&1 && adb wait-for-device
  [ "$(dev "tr -d '\\0' < /proc/device-tree/model")" = "spacemit k1-x MUSE-Pi-Pro board" ] ||
    { echo "这不是出厂系统（板名不对）" >&2; exit 1; }
  dev "grep -q ' /boot ' /proc/mounts && test -f $ENV" || { echo "出厂系统里没有 $ENV" >&2; exit 1; }
}
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
# 先写到旁边再改名：断电时不会留下半个文件。
put() { adb push "$1" "/tmp/qing-put" >/dev/null; dev "cp /tmp/qing-put $2.new && sync && mv $2.new $2 && sync && rm /tmp/qing-put"; }
set_mode() { dev "test -f $Q/qing.scr" || { echo "还没装：先 emmc-boot.sh install <目录>" >&2; exit 1; }
  dev "printf $1 > $Q/mode.new && sync && mv $Q/mode.new $Q/mode && sync"; }

install() {
  local dir=${1:?目录} f
  for f in $FILES; do [ -f "$dir/$f" ] || { echo "没有 $dir/$f" >&2; exit 1; }; done
  need_device
  mkdir -p "$OUT"
  python3 -I "$HERE/../rg34xxsp/mkscr.py" <(grep -v '^#' "$HERE/emmc-boot.cmd") "$OUT/qing.scr" riscv
  # 空间：新文件加 16 MiB 余量。换文件时旧的和新的同时在，所以不扣掉旧的。
  local need=16 free
  for f in $FILES; do need=$((need + $(stat -f %z "$dir/$f") / 1048576 + 1)); done
  free=$(dev "df -m /boot | tail -1 | tr -s ' ' | cut -d' ' -f4")
  [ "$free" -ge "$need" ] || { echo "/boot 只剩 $free MiB，要 $need MiB" >&2; exit 1; }
  # 两个槽（ADR 0059）：装进 a，a 就是好的；以前只有一个槽时放在 qing/ 下的文件删掉。
  dev "mkdir -p $Q/a && { test -f $Q/mode || printf 0 > $Q/mode; } && rm -rf $Q/b $Q/next $Q/Image $Q/initramfs.cpio.gz $Q/k1-musepi-pro.dtb"
  for f in $FILES; do
    echo "  $f"
    put "$dir/$f" "$Q/a/$f"
    [ "$(dev "sha256sum $Q/a/$f | cut -d' ' -f1")" = "$(sha "$dir/$f")" ] || { echo "$Q/a/$f 写进去的和原来的不一样" >&2; exit 1; }
  done
  # 数据盘（字体）跟着槽走，qinit 认的名字是 qing-data.squashfs。
  if [ -f "$dir/qing-data-device.squashfs" ]; then
    echo "  qing-data.squashfs"
    put "$dir/qing-data-device.squashfs" "$Q/a/qing-data.squashfs"
  fi
  put "$OUT/qing.scr" "$Q/qing.scr"
  dev "printf a > $Q/good.new && sync && mv $Q/good.new $Q/good && sync"
  # 钩子最后加：文件都在了才让 U-Boot 看到。
  if dev "grep -q '^qing_hook=' $ENV"; then
    echo "已经有钩子了"
  else
    dev "cat $ENV" > "$OUT/env_k1-x.txt.factory"
    [ -s "$OUT/env_k1-x.txt.factory" ] || { echo "读不到 $ENV" >&2; exit 1; }
    dev "test -f $ENV.qing-orig || cp $ENV $ENV.qing-orig"
    # 原文件末尾要是没有换行，钩子会接在最后一行上。
    { cat "$OUT/env_k1-x.txt.factory"; [ -z "$(tail -c1 "$OUT/env_k1-x.txt.factory")" ] || echo; cat "$HERE/emmc-boot-hook.txt"; } > "$OUT/env_k1-x.txt.hook"
    put "$OUT/env_k1-x.txt.hook" "$ENV"
    dev "chmod 644 $ENV"
    cmp -s <(dev "cat $ENV") "$OUT/env_k1-x.txt.hook" || { echo "写进去的和要写的不一样：emmc-boot.sh remove" >&2; exit 1; }
  fi
  status
  echo "装好了，现在还是开出厂系统。先重启一次看出厂系统照常起来，再 emmc-boot.sh qing"
}
status() {
  need_device
  dev "grep -q '^qing_hook=' $ENV" && echo "钩子：有" || echo "钩子：没有"
  dev "ls -l $Q 2>/dev/null; echo \"mode：\$(cat $Q/mode 2>/dev/null || echo 没有)（1 开 QingOS，别的开出厂系统）\"; df -m /boot | tail -1"
}
remove() {
  need_device
  if dev "test -f $ENV.qing-orig"; then
    dev "cp $ENV.qing-orig $ENV.new && sync && mv $ENV.new $ENV && sync"
    echo "换回了原来的 env_k1-x.txt"
  fi
  dev "rm -rf $Q && sync"
  echo "删了 $Q"
}

case "${1:-}" in
  install) shift; install "$@" ;;
  qing) need_device; set_mode 1; echo "以后开机开 QingOS。现在重启：adb reboot" ;;
  factory) need_device; set_mode 0; echo "以后开机开出厂系统" ;;
  status) status ;;
  remove) remove ;;
  *) sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
