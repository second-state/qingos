# 板子 musepipro 从 eMMC 独立开机（码客龙 Long Mini，dragon 2026-11-24 同意写 eMMC 的启动项）。
# emmc-boot.sh 把它编成 qing.scr，和主线的内核、initramfs、设备树一起放在 eMMC 启动分区（出厂系统里的 /boot）的 qing/ 里。
#
# 谁来跑它：BROM 照常从 eMMC 开出厂的 U-Boot。启动分区的 env_k1-x.txt 末尾加了钩子（emmc-boot-hook.txt），
# 把 bootcmd 换成「先 qing_hook，再 autoboot」。qing_hook 读到 qing/qing.scr 就执行它。
# 这个脚本不开机就回到 autoboot，开出厂系统。出厂的 U-Boot、内核、根分区都不动。
#
# 开哪个系统看 qing/mode 的第一个字节：是 1 开 QingOS，别的（或者没有这个文件）开出厂系统。
# U-Boot 只读这个分区，不写：分区是 ext4，U-Boot 的 ext4write 不可靠。mode 由 Linux 那边改（emmc-boot.sh qing、factory）。
# 按住机身的返回键（GPIO 72，低有效）上电：这一次开出厂系统。gpio 命令没有或者读不了时当成没按。
# QingOS 起不来又按键不管用时：从烧录孔救（emmc-boot.sh 开头写了办法）。
#
# 地址照 usbboot.cmd（booti 在这台上验过的）：内核 0x00200000，initramfs 0x21000000，设备树 0x31000000。
# 注意：setexpr 的数是十六进制，字符 1 是 31。

# usbboot.sh 经 fastboot 送主线来时设了 qing_usb：去跑它送的脚本。
# 钩子把 bootcmd 换掉了，usbboot.sh 自己改的 bootcmd 会被 env_k1-x.txt 盖回去（2026-11-27 板子上见到的）。
if test -n "${qing_usb}"; then
  source 0x08100000
fi

setenv qing_mode 30
if load mmc ${boot_devnum}:${bootfs_part} 0x30000000 qing/mode; then
  setexpr.b qing_mode *0x30000000
fi

if test "${qing_mode}" = 31; then
  if gpio input 72; then
    echo "qing: 返回键按着，这次开出厂系统"
  else
    echo "qing: 开 QingOS"
    # 出厂的启动命令是在 bootargs 后面接着加的：开不成 QingOS 时要把它改回原样。
    setenv qing_saved "${bootargs}"
    setenv bootargs "console=ttyGS0,115200 console=ttyS0,115200 earlycon=sbi clk_ignore_unused pd_ignore_unused init=/init panic=5 qing.slot=a qing.state=bootfs:qing-log"
    if load mmc ${boot_devnum}:${bootfs_part} 0x00200000 qing/Image; then
      if load mmc ${boot_devnum}:${bootfs_part} 0x21000000 qing/initramfs.cpio.gz; then
        setenv qing_initrd_size ${filesize}
        if load mmc ${boot_devnum}:${bootfs_part} 0x31000000 qing/k1-musepi-pro.dtb; then
          booti 0x00200000 0x21000000:${qing_initrd_size} 0x31000000
        fi
      fi
    fi
    echo "qing: QingOS 的文件缺了或者 booti 不认，开出厂系统"
    setenv bootargs "${qing_saved}"
  fi
fi
