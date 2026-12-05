# 板子 cubiea7z 开机起 QingOS。mk-sd.sh 编成 boot.scr，放在启动分区的根上。
# 厂商的 U-Boot 2018 先找 extlinux/extlinux.conf，没有就找 boot.scr。devtype、devnum、distro_bootpart 是它给的。
#
# 第一步只起槽 a，不选槽、不存环境：厂商的 U-Boot 把环境存在哪还没查（README.md「还没做」）。
# 地址自己写，不用厂商环境里的：0x48000000 起 16 MiB 是 BL31，不能压上去（qing-cubie-a7z.dts）。
#   内核 0x40200000（2 MiB 对齐，Image 不到 64 MiB，到 0x44200000 为止）
#   设备树 0x46000000，initramfs 0x4a000000
# 用不压缩的 Image：U-Boot 2018.07 的 booti 不会解压。

setenv qing_slot a
setenv bootargs "console=ttyS0,115200 earlycon init=/init panic=5 qing.slot=${qing_slot}"
load ${devtype} ${devnum}:${distro_bootpart} 0x40200000 /${qing_slot}/Image
load ${devtype} ${devnum}:${distro_bootpart} 0x4a000000 /${qing_slot}/initramfs.cpio.gz
setenv qing_initrd_size ${filesize}
load ${devtype} ${devnum}:${distro_bootpart} 0x46000000 /${qing_slot}/qing-cubie-a7z.dtb
booti 0x40200000 0x4a000000:${qing_initrd_size} 0x46000000

echo "qing: 槽 ${qing_slot} 起不来"
