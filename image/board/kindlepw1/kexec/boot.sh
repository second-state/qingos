#!/bin/sh
# 板子 kindlepw1 开机选槽。在出厂系统里跑（busybox 的 sh），放在用户盘的 vp/boot.sh。
# 做的事和 rg34xxsp 的 boot.cmd 一样（照 RAUC 的 bootchooser）：
#   BOOT_ORDER 先试谁，BOOT_a_LEFT、BOOT_b_LEFT 还剩几次。每次给选中的槽减一，存好，再跳进去。
#   系统跑满 20 秒，qinit 把这个槽的次数改回 3。新槽三次起不来，下一次就选旧槽。
# 起不来时板子怎么回到这里：主线内核或 QingOS 卡死，看门狗复位，出厂系统开机。
#
#   boot.sh [目录]        目录默认 /mnt/us/vp
#   QING_DRY=1 boot.sh    只选槽、存次数、打印槽的名字，不跳（测试用）
#   QING_AUTO=1 boot.sh   出厂系统开机时自己跑的那一次。有两种情况不跳，留在出厂系统（退出码 2）：
#                         目录里有文件 STAY；两个槽的次数都用完了（连着起不来，再试只会一直重启）。
#                         留下以后，人手动跑一次不带 QING_AUTO 的 boot.sh，次数才重置。
D=${1:-/mnt/us/vp}
ENV=$D/boot.env
PATH=$PATH:/sbin:/usr/sbin

# 不用 `.` 读：文件在 FAT 上，谁都能写。只取认得的三行。
val() { sed -n "s/^$1=\"\{0,1\}\([a-z0-9 ]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$ENV" 2>/dev/null | tail -n 1; }
BOOT_ORDER=$(val BOOT_ORDER); A=$(val BOOT_a_LEFT); B=$(val BOOT_b_LEFT)
case "$BOOT_ORDER" in "a b"|"b a") ;; *) BOOT_ORDER="a b" ;; esac
case "$A" in [0-3]) ;; *) A=3 ;; esac
case "$B" in [0-3]) ;; *) B=3 ;; esac

if [ -n "$QING_AUTO" ] && [ -e "$D/STAY" ]; then
  echo "qing: 有 $D/STAY，留在出厂系统" >&2
  exit 2
fi

has() { [ -f "$D/$1/boot.img" ] && [ -f "$D/$1/rootfs.cpio.gz" ]; }
slot=
for s in $BOOT_ORDER; do
  [ -z "$slot" ] || break
  # 槽里的文件不全：不试它，也不扣它的次数。
  has "$s" || continue
  if [ "$s" = a ] && [ "$A" -gt 0 ]; then A=$((A-1)); slot=a; fi
  if [ "$s" = b ] && [ "$B" -gt 0 ]; then B=$((B-1)); slot=b; fi
done
if [ -z "$slot" ] && [ -n "$QING_AUTO" ]; then
  echo "qing: 两个槽都连着起不来，留在出厂系统（a 剩 $A b 剩 $B）" >&2
  exit 2
fi
if [ -z "$slot" ]; then
  # 两个槽的次数都用完了：都重置，从排第一的、文件齐的那个起（总要起一个）。
  A=3; B=3
  for s in $BOOT_ORDER; do
    if [ -z "$slot" ] && has "$s"; then slot=$s; fi
  done
  [ "$slot" = a ] && A=2
  [ "$slot" = b ] && B=2
fi
if [ -z "$slot" ]; then
  echo "qing: 两个槽都没有 boot.img 和 rootfs.cpio.gz，不跳" >&2
  exit 1
fi

# 先写旁边的文件、刷盘，再改名：断电时读到的总是完整的一份。
printf 'BOOT_ORDER="%s"\nBOOT_a_LEFT="%s"\nBOOT_b_LEFT="%s"\n' "$BOOT_ORDER" "$A" "$B" > "$ENV.new" && sync && mv "$ENV.new" "$ENV" && sync || {
  # 次数存不下去：自动跑的时候不跳。不然坏的槽扣不到次数，设备会一直重启。
  echo "qing: 存不了 $ENV" >&2
  [ -n "$QING_AUTO" ] && exit 2
}
echo "qing: 起槽 $slot（BOOT_ORDER=$BOOT_ORDER a 剩 $A b 剩 $B）"
[ -n "$QING_DRY" ] && { echo "$slot"; exit 0; }

# 用户盘上的文件不能直接执行，拷到内存里跑。
cp "$D/kload" /tmp/kload && chmod +x /tmp/kload || exit 1
lsmod | grep -q kexec_mod || insmod "$D/kexec-mod.ko" symbol_lookup=0x$(grep ' kallsyms_lookup_name$' /proc/kallsyms | cut -d' ' -f1) || exit 1
/tmp/kload "$D/$slot/boot.img" -s "$slot" || exit 1
sync
exec /tmp/kload -e
