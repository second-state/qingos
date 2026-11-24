# 板子 musepipro 开机选槽（ADR 0053 第 7 条）。mk-sd.sh 用 mkimage 编成 boot.scr，放在启动分区（bootfs）的根上。
# 厂商 U-Boot 开机从 bootfs 导入 env_k1-x.txt，那里把 bootcmd 换成「读 boot.scr、执行」。boot_devnum、bootfs_part 是 U-Boot 给的。
#
# 照 RAUC 的 bootchooser，和板子 rg34xxsp 一样：BOOT_ORDER 先试谁，BOOT_a_LEFT、BOOT_b_LEFT 还剩几次。
# 不同的是次数存在哪：厂商 U-Boot 的环境在卡上的 env 分区（0x60000），qinit 读不到它的位置。
# 所以只把这三个变量导出成启动分区上的 uboot.env（env export -c，带 CRC，和 qbootenv 读的格式一样），用 fatwrite 写回去。
# 系统跑满 20 秒，qinit 把这个槽的次数改回 3（qbootenv）。uboot.env 没有或者 CRC 不对时用下面的默认值：最坏是起槽 a。
#
# 注意：setexpr 写的是十六进制（没有 0x）；次数只在 0 到 3 之间，和十进制一样。

setenv qing_env ${ramdisk_addr}
if load mmc ${boot_devnum}:${bootfs_part} ${qing_env} uboot.env; then
  env import -c ${qing_env} ${filesize} BOOT_ORDER BOOT_a_LEFT BOOT_b_LEFT
fi
test -n "${BOOT_ORDER}" || setenv BOOT_ORDER "a b"
test -n "${BOOT_a_LEFT}" || setenv BOOT_a_LEFT 3
test -n "${BOOT_b_LEFT}" || setenv BOOT_b_LEFT 3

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
env export -c -s 0x4000 ${qing_env} BOOT_ORDER BOOT_a_LEFT BOOT_b_LEFT
fatwrite mmc ${boot_devnum}:${bootfs_part} ${qing_env} uboot.env 0x4000

# qing_extra：开发卡（devloop.cmd）加的启动参数，平常是空的。
# pd_ignore_unused：电源域的驱动（patches/0023）开机后会把没人用的域关掉，音频、GNSS 这些域里有什么还没查清，先都留着。
# console=ttyGS0：内核的日志也出在调试线的串口上（ADR 0055）。写在前面：/dev/console 认最后一个，还是硬件串口。没有调试线的机型上它不起作用。
setenv bootargs "console=ttyGS0,115200 console=ttyS0,115200 earlycon=sbi clk_ignore_unused pd_ignore_unused init=/init panic=5 qing.slot=${qing_slot} ${qing_extra}"
load mmc ${boot_devnum}:${bootfs_part} ${kernel_addr_r} /${qing_slot}/Image
load mmc ${boot_devnum}:${bootfs_part} ${ramdisk_addr} /${qing_slot}/initramfs.cpio.gz
setenv qing_initrd_size ${filesize}
load mmc ${boot_devnum}:${bootfs_part} ${dtb_addr} /${qing_slot}/k1-musepi-pro.dtb
booti ${kernel_addr_r} ${ramdisk_addr}:${qing_initrd_size} ${dtb_addr}

# 走到这里是这个槽的文件缺了或者坏了：重启，下次用掉的次数已经存了，用完就换另一个槽。
echo "qing: 槽 ${qing_slot} 起不来，重启"
reset
