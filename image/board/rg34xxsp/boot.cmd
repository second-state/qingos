# 板子 rg34xxsp 开机选槽（ADR 0053 第 7 条）。mk-sd.sh 用 mkimage 编成 boot.scr，放在启动分区的根上。
# U-Boot 的 distro_bootcmd 找不到 extlinux/extlinux.conf 就找它，devtype、devnum、distro_bootpart 是它给的。
#
# 照 RAUC 的 bootchooser：BOOT_ORDER 先试谁，BOOT_a_LEFT、BOOT_b_LEFT 还剩几次。
# 每次开机给选中的槽减一，存环境（uboot.env），再起它。系统跑满 20 秒，qinit 把这个槽的次数改回 3（qbootenv）。
# 两个都用完了：都重置成 3，从 BOOT_ORDER 的第一个起（总要起一个）。
# uboot.env 没有或者 CRC 不对时 U-Boot 用编进去的默认环境，下面这几行补上默认值：最坏是起槽 a。
#
# 注意：setexpr 写的是十六进制（没有 0x）；次数只在 0 到 3 之间，和十进制一样。

test -n "${BOOT_ORDER}" || setenv BOOT_ORDER "a b"
test -n "${BOOT_a_LEFT}" || setenv BOOT_a_LEFT 3
test -n "${BOOT_b_LEFT}" || setenv BOOT_b_LEFT 3
test -n "${FDT_FILE}" || setenv FDT_FILE @FDT_FILE@
# 没定过用哪份设备树（上面那行 mk-sd.sh 只在指定了屏和内存时留着）：照内存猜，存进环境。
# SPL 认出的内存类型在内存控制器的 MSTR 里（0x047fb000，第 3 位是 LPDDR3）。
# 见过的两种机器：LPDDR4 配屏 v1，LPDDR3 配屏 v2（12-15）。猜错了改 uboot.env 的 FDT_FILE。
if test -z "${FDT_FILE}"; then
  setexpr.l qing_lp3 *0x047fb000 "&" 0x8
  if test "${qing_lp3}" = 8; then
    setenv FDT_FILE qing-rg34xx-sp-v2-lpddr3.dtb
  else
    setenv FDT_FILE qing-rg34xx-sp.dtb
  fi
  echo "qing: 内存 MSTR&8=${qing_lp3}，设备树 ${FDT_FILE}"
fi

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
saveenv

setenv bootargs "console=ttyS0,115200 init=/init panic=5 qing.slot=${qing_slot}"
load ${devtype} ${devnum}:${distro_bootpart} ${kernel_addr_r} /${qing_slot}/Image
load ${devtype} ${devnum}:${distro_bootpart} ${ramdisk_addr_r} /${qing_slot}/initramfs.cpio.gz
setenv qing_initrd_size ${filesize}
load ${devtype} ${devnum}:${distro_bootpart} ${fdt_addr_r} /${qing_slot}/${FDT_FILE}
booti ${kernel_addr_r} ${ramdisk_addr_r}:${qing_initrd_size} ${fdt_addr_r}

# 走到这里是这个槽的文件缺了或者坏了：重启，下次用掉的次数已经存了，用完就换另一个槽。
echo "qing: 槽 ${qing_slot} 起不来，重启"
reset
