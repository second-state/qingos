# 板子 musepipro 从 eMMC 独立开机（码客龙 Long Mini，dragon 2026-11-24 同意写 eMMC 的启动项）。
# emmc-boot.sh 把它编成 qing.scr，和主线的内核、initramfs、设备树一起放在 eMMC 启动分区（出厂系统里的 /boot）的 qing/ 里。
#
# 谁来跑它：BROM 照常从 eMMC 开出厂的 U-Boot。启动分区的 env_k1-x.txt 末尾加了钩子（emmc-boot-hook.txt），
# 把 bootcmd 换成「先 qing_hook，再 autoboot」。qing_hook 读到 qing/qing.scr 就执行它。
# 这个脚本不开机就回到 autoboot，开出厂系统。出厂的 U-Boot、内核、根分区都不动。
#
# 开哪个系统看 qing/mode 的第一个字节：是 1 开 QingOS，别的（或者没有这个文件）开出厂系统。
# U-Boot 只读这个分区，不写：分区是 ext4，U-Boot 的 ext4write 不可靠。mode 由 Linux 那边改（emmc-boot.sh qing、factory）。
#
# 两个槽（ADR 0059）：qing/a/、qing/b/。qing/good 的第一个字节是好的槽，qing/next 是要试的槽加一个编号（升级时 Linux 写）。
# U-Boot 只写一个块：eMMC 的 env 分区（第 2 个）的最后一个块，「试次块」：
#   0..3 魔数 QTRY，4 试了几次，8..71 正在试的那份 next 的原样（64 字节，不够补 0）。
# next 和试次块里的不一样：新的一次试，记 1。一样：次数不到 3 加 1，到了 3 开 good。
# qinit 跑满 20 秒：next 的槽就是自己时 good 改成自己，删掉 next；不是自己（退回了）也删掉 next。
# 按住机身的返回键（GPIO 72，低有效）上电：这一次开出厂系统。gpio 命令没有或者读不了时当成没按。
# QingOS 起不来又按键不管用时：从烧录孔救（emmc-boot.sh 开头写了办法）。
#
# 地址照 usbboot.cmd（booti 在这台上验过的）：内核 0x00200000，initramfs 0x21000000，设备树 0x31000000。
# mode 放 0x30000000，next 0x30001000，good 0x30002000，试次块 0x30003000。
# 注意：setexpr 的数是十六进制，字符 1 是 31，a 是 61，b 是 62。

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
    setenv qing_good 61
    if load mmc ${boot_devnum}:${bootfs_part} 0x30002000 qing/good; then
      setexpr.b qing_good *0x30002000
    fi
    if test "${qing_good}" != 62; then
      setenv qing_good 61
    fi
    setenv qing_try ${qing_good}
    mw.b 0x30001000 0 40
    if load mmc ${boot_devnum}:${bootfs_part} 0x30001000 qing/next; then
      setexpr.b qing_next *0x30001000
      if test "${qing_next}" = 61 -o "${qing_next}" = 62; then
        if test "${qing_next}" != "${qing_good}"; then
          mmc dev ${boot_devnum}
          part start mmc ${boot_devnum} 2 qing_ps
          part size mmc ${boot_devnum} 2 qing_pz
          setexpr qing_blk ${qing_ps} + ${qing_pz}
          setexpr qing_blk ${qing_blk} - 1
          mw.b 0x30003000 0 200
          mmc read 0x30003000 ${qing_blk} 1
          setexpr.l qing_magic *0x30003000
          setenv qing_cnt 0
          if test "${qing_magic}" = 59525451; then
            if cmp.b 0x30001000 0x30003008 40; then
              setexpr.b qing_cnt *0x30003004
            fi
          fi
          # 块里的次数不是 1、2、3（坏了）：当新的一次试。
          if test "${qing_cnt}" != 1 -a "${qing_cnt}" != 2 -a "${qing_cnt}" != 3; then
            setenv qing_cnt 0
          fi
          if test "${qing_cnt}" = 0; then
            mw.l 0x30003000 59525451
            cp.b 0x30001000 0x30003008 40
          fi
          if test "${qing_cnt}" = 3; then
            echo "qing: 新的槽试了三次没站住，开 good"
          else
            setexpr qing_cnt ${qing_cnt} + 1
            mw.b 0x30003004 ${qing_cnt}
            mmc write 0x30003000 ${qing_blk} 1
            setenv qing_try ${qing_next}
            echo "qing: 试新的槽，第 ${qing_cnt} 次"
          fi
        fi
      fi
    fi
    # 出厂的启动命令是在 bootargs 后面接着加的：开不成 QingOS 时要把它改回原样。
    setenv qing_saved "${bootargs}"
    for qing_c in ${qing_try} ${qing_good}; do
      setenv qing_s a
      if test "${qing_c}" = 62; then
        setenv qing_s b
      fi
      echo "qing: 开 QingOS，槽 ${qing_s}"
      setenv bootargs "console=ttyGS0,115200 console=ttyS0,115200 earlycon=sbi clk_ignore_unused pd_ignore_unused init=/init panic=5 qing.slot=${qing_s} qing.state=bootfs:qing-log"
      if load mmc ${boot_devnum}:${bootfs_part} 0x00200000 qing/${qing_s}/Image; then
        if load mmc ${boot_devnum}:${bootfs_part} 0x21000000 qing/${qing_s}/initramfs.cpio.gz; then
          setenv qing_initrd_size ${filesize}
          if load mmc ${boot_devnum}:${bootfs_part} 0x31000000 qing/${qing_s}/k1-musepi-pro.dtb; then
            booti 0x00200000 0x21000000:${qing_initrd_size} 0x31000000
          fi
        fi
      fi
      echo "qing: 槽 ${qing_s} 的文件缺了或者 booti 不认"
    done
    echo "qing: 开出厂系统"
    setenv bootargs "${qing_saved}"
  fi
fi
