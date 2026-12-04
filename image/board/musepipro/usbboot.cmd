# usbboot.sh 经 fastboot 送给厂商 U-Boot 的脚本，和内核、initramfs、设备树拼成一块送到 fastboot 的缓冲（0x08000000）。
# 缓冲的头 1 MiB 空着：continue 以后 U-Boot 把 eMMC 上的 env_k1-x.txt 读到 0x08000000（先清 0x4000 字节），会盖掉开头。
# 脚本在 0x08100000，usbboot.sh 把 bootcmd（烧录模式下是 fastboot_bootcmd）改成 source 0x08100000。
# @...@ 是 usbboot.sh 填的：三样东西在缓冲里的地址和大小（十六进制）、启动参数。
# 不用 FIT：这个 U-Boot 的 bootm 不认 dtc 编的 FIT（iminfo 过，bootm start 不过，11-23 没查出原因）。
# 照出厂系统平常的办法：拷到 booti 的地址（内存起点加 2 MiB、ramdisk_addr、dtb_addr），booti。
cp.b @KADDR@ 0x00200000 @KSIZE@
cp.b @RADDR@ 0x21000000 @RSIZE@
cp.b @DADDR@ 0x31000000 @DSIZE@
setenv bootargs '@ARGS@'
# 看门狗：主线没有 K1 看门狗的驱动，不会喂它。内核卡死时到点复位，回到出厂系统，不用人断电。@WDT@ 是毫秒。
wdt dev watchdog@D4080000
wdt start @WDT@
booti 0x00200000 0x21000000:@RSIZE@ 0x31000000
# booti 不认内核时不会跳走：落到这里，从 eMMC 开出厂系统，在启动参数里留一个标记（/proc/cmdline 里的 qing.m）。
# 烧录模式下 U-Boot 没有导入 eMMC 上的 env_k1-x.txt，也没设启动设备：这里照 board_late_init 补上。
setenv boot_device mmc
setenv boot_devnum 2
setenv bootfs_devname mmc
setenv bootfs_part 5
if load mmc 2:5 0x30000000 env_k1-x.txt; then
  env import -t 0x30000000 ${filesize}
fi
setenv set_mmc_args 'setenv bootargs "${bootargs}" rootwait rootfstype=${mmc_rootfstype} qing.m=booti_fail'
run mmc_boot
