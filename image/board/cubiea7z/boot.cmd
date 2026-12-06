# 板子 cubiea7z 开机选槽，起 QingOS。mk-sd.sh 编成 boot.scr，放在启动分区的根上。
# 厂商的 U-Boot 2018 先找 extlinux/extlinux.conf，没有就找 boot.scr。devtype、devnum、distro_bootpart 是它给的。
#
# 选槽照 rg34xxsp 的 boot.cmd（ADR 0060）：BOOT_ORDER 先试谁，BOOT_a_LEFT、BOOT_b_LEFT 还剩几次。
# 每次开机给选中的槽减一，存下来，再起它。系统跑满 20 秒，qinit 把这个槽的次数改回 3（qbootenv）。
# 两个都用完了：都重置成 3，从 BOOT_ORDER 的第一个起。
#
# 存的地方和 rg34xxsp 一样，是启动分区上的 uboot.env（CRC 加「键=值」，qbootenv 读写）。
# 但不用 saveenv：厂商的 U-Boot 把环境存到它自己的分区上，这张卡上没有那个分区。
# 这里自己读写：load 加 env import -c 读，env export -c 加 fatwrite 写。没有这个文件、CRC 不对，用下面的默认值。
#
# 地址自己写，不用厂商环境里的：0x48000000 起 16 MiB 是 BL31，不能压上去（qing-cubie-a7z.dts）。
#   内核 0x40200000（2 MiB 对齐，Image 不到 64 MiB，到 0x44200000 为止）
#   环境 0x45000000（最多 256 KiB），设备树 0x46000000，initramfs 0x4a000000
# 用不压缩的 Image：U-Boot 2018.07 的 booti 不会解压。
# setexpr 写的是十六进制（没有 0x）；次数只在 0 到 3 之间，和十进制一样。

setenv qing_env 0x45000000
if load ${devtype} ${devnum}:${distro_bootpart} ${qing_env} /uboot.env; then
  env import -c ${qing_env} ${filesize} || echo "qing: uboot.env 的 CRC 不对，用默认值"
fi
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
env export -c ${qing_env} BOOT_ORDER BOOT_a_LEFT BOOT_b_LEFT FDT_FILE
# 2018.07 的 env export -c 不看 -s：CRC 盖满厂商编译时的 CONFIG_ENV_SIZE。读回去试出这个大小，文件就写这么大。
setenv qing_env_size
for n in 0x10000 0x20000 0x40000; do
  if test -z "${qing_env_size}" && env import -c ${qing_env} ${n}; then
    setenv qing_env_size ${n}
  fi
done
# 文件名不带 /：2018.07 的 fatwrite 不认路径，会把 / 当成文件名的一部分。
fatwrite ${devtype} ${devnum}:${distro_bootpart} ${qing_env} uboot.env ${qing_env_size} || echo "qing: 写不了 uboot.env"

setenv bootargs "console=ttyS0,115200 earlycon init=/init panic=5 qing.slot=${qing_slot}"
load ${devtype} ${devnum}:${distro_bootpart} 0x40200000 /${qing_slot}/Image
load ${devtype} ${devnum}:${distro_bootpart} 0x4a000000 /${qing_slot}/initramfs.cpio.gz
setenv qing_initrd_size ${filesize}
load ${devtype} ${devnum}:${distro_bootpart} 0x46000000 /${qing_slot}/${FDT_FILE}
booti 0x40200000 0x4a000000:${qing_initrd_size} 0x46000000

# 走到这里是这个槽的文件缺了或者坏了：重启，下次用掉的次数已经存了，用完就换另一个槽。
echo "qing: 槽 ${qing_slot} 起不来，重启"
reset
