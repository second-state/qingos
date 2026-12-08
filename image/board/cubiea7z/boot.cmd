# 板子 cubiea7z 开机选槽，起 QingOS。mk-sd.sh 编成 boot.scr，放在启动分区的根上。
# 厂商的 U-Boot 2018 先找 extlinux/extlinux.conf，没有就找 boot.scr。devtype、devnum、distro_bootpart 是它给的。
#
# 选槽照 rg34xxsp 的 boot.cmd（ADR 0060）：BOOT_ORDER 先试谁，BOOT_a_LEFT、BOOT_b_LEFT 还剩几次。
# 每次开机给选中的槽减一，存下来，再起它。系统跑满 20 秒，qinit 把这个槽的次数改回 3（qbootenv）。
# 两个都用完了：都重置成 3，从 BOOT_ORDER 的第一个起。
#
# 次数存在卡上分区外的两块固定扇区（ADR 0060），不存在启动分区上：每次开机都写，写 FAT 时断电会坏整个分区，两个槽都在上面。
#   A 在 16 MiB（扇区 0x8000），B 在 20 MiB（扇区 0xA000）。各占一个 4 MiB 的擦除单元，断电只坏正在写的那一块。
#   每份是 U-Boot 环境的格式（CRC 加「键=值」），qbootenv::raw 也读写它。QING_SEQ 是 0、1、2 转着数，比前一份大一的那份是新的。
#   读两份，用新的那份；写的时候写旧的那份。两份都坏了用下面的默认值。
# 不用 saveenv：厂商的 U-Boot 把环境存到它自己的分区上，这张卡上没有那个分区。
#
# 地址自己写，不用厂商环境里的：0x48000000 起 16 MiB 是 BL31，不能压上去（qing-cubie-a7z.dts）。
#   内核 0x40200000（2 MiB 对齐，Image 不到 64 MiB，到 0x44200000 为止）
#   环境 A 0x45000000、B 0x45040000（各最多 256 KiB），设备树 0x46000000，initramfs 0x4a000000
# 用不压缩的 Image：U-Boot 2018.07 的 booti 不会解压。
# setexpr 写的是十六进制（没有 0x）；次数只在 0 到 3 之间，和十进制一样。

${devtype} dev ${devnum}
# 环境有多大是厂商编译时定的（CONFIG_ENV_SIZE），不知道：三种大小挨个试，CRC 对的那个就是。
setenv QING_SEQ
if ${devtype} read 0x45000000 0x8000 0x200; then
  for n in 0x10000 0x20000 0x40000; do
    if test -z "${qing_size_a}" && env import -c 0x45000000 ${n}; then
      setenv qing_size_a ${n}
      setenv qing_seq_a ${QING_SEQ}
    fi
  done
fi
setenv QING_SEQ
if ${devtype} read 0x45040000 0xA000 0x200; then
  for n in 0x10000 0x20000 0x40000; do
    if test -z "${qing_size_b}" && env import -c 0x45040000 ${n}; then
      setenv qing_size_b ${n}
      setenv qing_seq_b ${QING_SEQ}
    fi
  done
fi
# 用哪份：只有一份对就用它；两份都对，B 比 A 大一（0 到 1、1 到 2、2 到 0）用 B，不然用 A。
setenv qing_from
test -n "${qing_size_a}" && setenv qing_from a
if test -n "${qing_size_b}"; then
  test -z "${qing_from}" && setenv qing_from b
  setenv qing_ab "${qing_seq_a}${qing_seq_b}"
  if test "${qing_ab}" = 01 || test "${qing_ab}" = 12 || test "${qing_ab}" = 20; then
    setenv qing_from b
  fi
fi
# 后读的是 B：用 A 时再读一遍 A，盖掉 B 的值。
if test "${qing_from}" = a && test -n "${qing_size_b}"; then
  env import -c 0x45000000 ${qing_size_a}
fi
test -z "${qing_from}" && echo "qing: 两份环境都读不出来，用默认值"
test -n "${BOOT_ORDER}" || setenv BOOT_ORDER "a b"
test -n "${BOOT_a_LEFT}" || setenv BOOT_a_LEFT 3
test -n "${BOOT_b_LEFT}" || setenv BOOT_b_LEFT 3
# 这台用哪份设备树。在线升级写槽前要读它（qconsole 的 ota.rs），没有就不装：所以和次数一起存。
test -n "${FDT_FILE}" || setenv FDT_FILE qing-cubie-a7z.dtb

setenv qing_slot
for s in ${BOOT_ORDER}; do
  if test -z "${qing_slot}"; then
    if test "${s}" = a && test ${BOOT_a_LEFT} -gt 0; then
      setexpr BOOT_a_LEFT ${BOOT_a_LEFT} - 1
      setenv qing_slot a
    fi
    if test "${s}" = b && test ${BOOT_b_LEFT} -gt 0; then
      setexpr BOOT_b_LEFT ${BOOT_b_LEFT} - 1
      setenv qing_slot b
    fi
  fi
done

if test -z "${qing_slot}"; then
  echo "qing: 两个槽的次数都用完了，重置"
  setenv BOOT_a_LEFT 3
  setenv BOOT_b_LEFT 3
  for s in ${BOOT_ORDER}; do
    test -n "${qing_slot}" || setenv qing_slot ${s}
  done
fi

echo "qing: 起槽 ${qing_slot}（BOOT_ORDER=${BOOT_ORDER} a 剩 ${BOOT_a_LEFT} b 剩 ${BOOT_b_LEFT}）"
# 写旧的那份（都坏了写 A），QING_SEQ 加一。
if test "${qing_from}" = a; then
  setenv qing_to_lba 0xA000
  setenv qing_seq ${qing_seq_a}
else
  setenv qing_to_lba 0x8000
  setenv qing_seq ${qing_seq_b}
fi
if test "${qing_seq}" = 0; then
  setenv QING_SEQ 1
elif test "${qing_seq}" = 1; then
  setenv QING_SEQ 2
else
  setenv QING_SEQ 0
fi
env export -c 0x45000000 BOOT_ORDER BOOT_a_LEFT BOOT_b_LEFT FDT_FILE QING_SEQ
# 2018.07 的 env export -c 不看 -s：CRC 盖满厂商编译时的 CONFIG_ENV_SIZE。读回去试出这个大小，就写这么多扇区。
setenv qing_env_size
for n in 0x10000 0x20000 0x40000; do
  if test -z "${qing_env_size}" && env import -c 0x45000000 ${n}; then
    setenv qing_env_size ${n}
  fi
done
setexpr qing_blocks ${qing_env_size} / 0x200
${devtype} write 0x45000000 ${qing_to_lba} ${qing_blocks} || echo "qing: 写不了次数"

setenv bootargs "console=ttyS0,115200 earlycon init=/init panic=5 qing.slot=${qing_slot}"
load ${devtype} ${devnum}:${distro_bootpart} 0x40200000 /${qing_slot}/Image
load ${devtype} ${devnum}:${distro_bootpart} 0x4a000000 /${qing_slot}/initramfs.cpio.gz
setenv qing_initrd_size ${filesize}
load ${devtype} ${devnum}:${distro_bootpart} 0x46000000 /${qing_slot}/${FDT_FILE}
# 看门狗（ADR 0060）：起内核以前就开，内核在驱动起来以前卡死也能复位。寄存器照主线 sunxi_wdt.c 的 A523（A733 一样）。
#   0x10 配置：钥匙 0x16aa，复位整台机器。0x14 模式：钥匙，超时 0xb（16 秒，最长），开。0x0c 控制：重新数。
# 内核的驱动看到它开着就接着喂（WATCHDOG_HANDLE_BOOT_ENABLED），最多替 qinit 喂 60 秒。
mw.l 0x02050010 0x16aa0001
mw.l 0x02050014 0x16aa00b1
mw.l 0x0205000c 0x000014af
booti 0x40200000 0x4a000000:${qing_initrd_size} 0x46000000

# 走到这里是这个槽的文件缺了或者坏了：重启，下次用掉的次数已经存了，用完就换另一个槽。
echo "qing: 槽 ${qing_slot} 起不来，重启"
reset
