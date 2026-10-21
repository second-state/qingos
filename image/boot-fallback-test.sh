#!/usr/bin/env bash
# 升级的退回在真的 systemd-boot 上对不对：QEMU 的 arm64 UEFI 起 Debian 13 的 systemd-boot（和板子同一支 257），
# 启动分区上放 a、b 两个槽的启动项，看它选哪个（内核命令行里的 qing.slot）。内核起不来没关系，只看命令行。
# 规则在 crates/qconsole/src/ota.rs 开头；10-21 用它确认了只写 `default qing-b*` 时坏的 b 会一直被选中。
#
#   image/boot-fallback-test.sh          # 要 docker、qemu、mtools，和 image/out/unoq/Image（ARCH=arm64 image/docker/build.sh）
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=image/out/boot-fallback
KERNEL=image/out/unoq/Image
[ -f "$KERNEL" ] || { echo "没有 $KERNEL：先 ARCH=arm64 image/docker/build.sh" >&2; exit 1; }
mkdir -p "$OUT"
if [ ! -f "$OUT/systemd-bootaa64.efi" ]; then
  # 容器要在 Apple 芯片上跑（arm64），装出来的才是 aa64 版。目录要在 home 下面，colima 才共享。
  docker run --rm -v "$PWD/$OUT:/out" debian:trixie bash -c \
    'apt-get update -qq >/dev/null && apt-get install -y -qq systemd-boot-efi >/dev/null 2>&1 && cp /usr/lib/systemd/boot/efi/systemd-bootaa64.efi /out/'
fi
FW=$(dirname "$(command -v qemu-system-aarch64)")/../share/qemu/edk2-aarch64-code.fd

SORT1='sort-key   qing\nversion    1\n'
SORT2='sort-key   qing\nversion    2\n'
SORT3='sort-key   qing\nversion    3\n'
fail=0

# 一种情况：名字、loader.conf 的 default、a 的文件名和排序行、b 的文件名和排序行、该选的槽。
case_() {
  local name=$1 default=$2 fa=$3 sa=$4 fb=$5 sb=$6 want=$7 img=$OUT/esp.img
  rm -f "$img"; truncate -s 120M "$img"; mformat -i "$img" -F ::
  mmd -i "$img" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries ::/k
  mcopy -i "$img" "$OUT/systemd-bootaa64.efi" ::/EFI/BOOT/BOOTAA64.EFI
  mcopy -i "$img" "$KERNEL" ::/k/Image
  printf 'timeout 0\ndefault %s\n' "$default" | mcopy -i "$img" - ::/loader/loader.conf
  for s in a b; do
    local f=$fa sort=$sa; [ $s = b ] && f=$fb sort=$sb
    printf '%btitle      擎 qing（%s）\nlinux      /k/Image\noptions    console=ttyAMA0 panic=-1 qing.slot=%s\n' "$sort" $s $s \
      | mcopy -i "$img" - "::/loader/entries/$f"
  done
  cp "$FW" "$OUT/code.fd"; truncate -s 64M "$OUT/code.fd"; rm -f "$OUT/vars.fd"; truncate -s 64M "$OUT/vars.fd"
  timeout 60 qemu-system-aarch64 -M virt -cpu cortex-a57 -m 1G -nographic -no-reboot \
    -drive if=pflash,format=raw,file="$OUT/code.fd",readonly=on -drive if=pflash,format=raw,file="$OUT/vars.fd" \
    -drive if=virtio,format=raw,file="$img" > "$OUT/qemu.log" 2>&1 || true
  local got; got=$(grep -a -o 'qing.slot=[ab]' "$OUT/qemu.log" | head -1 | cut -d= -f2 || true)
  if [ "$got" = "$want" ]; then echo "  ok   ${name}：进了 ${got}"; else echo "  FAIL ${name}：该进 $want，进了 ${got:-（没起来）}"; fail=1; fi
}

echo "== systemd-boot 选哪个槽"
case_ "b 刚升级"                 'qing-*' qing-a.conf    "$SORT1" qing-b+3.conf   "$SORT2" b
case_ "b 三次用完，退回 a"        'qing-*' qing-a.conf    "$SORT1" qing-b+0-3.conf "$SORT2" a
case_ "从 b 再升到 a"             'qing-*' qing-a+3.conf  "$SORT3" qing-b.conf     "$SORT2" a
case_ "老脚本装的 a，b 三次用完"   'qing-*' qing-a.conf    ''       qing-b+0-3.conf "$SORT1" a
case_ "旧规则 default qing-b*：坏的 b 还会被选（所以不能这样写）" 'qing-b*' qing-a.conf '' qing-b+0-3.conf '' b
[ $fail = 0 ] && echo "== 全部通过" || { echo "== 有失败"; exit 1; }
